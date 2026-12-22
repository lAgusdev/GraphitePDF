use std::{collections::HashSet, path::Path};

use graphite_core::{
    BLANK_PAGE_SIZE, ImageData, NotebookSnapshot, PageInfo, PagePaper, PageTemplate, PointData,
    ShapeData, StrokeData, TEXT_PAD, TextBoxData, is_uniform_width, pen_alpha,
    pen_pressure_factor, pen_width_multiplier, text_wrap_width, variable_width_outline,
};
use lopdf::{
    Dictionary, Document as LoDoc, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};

use crate::font::{FontSet, hex_string};

/// Opacidad del relleno de figuras (igual que en pantalla).
const SHAPE_FILL_ALPHA: f32 = 0.3;
const GS_HIGHLIGHT: &str = "GrHL";
const GS_BRUSH: &str = "GrBR";
const GS_FILL: &str = "GrFI";

/// Opciones de exportación.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    /// Páginas a exportar, en orden (permite rangos, páginas insertadas, duplicadas o reordenadas).
    pub pages: Vec<PageInfo>,
    /// Modo impresión: hoja blanca y tinta muy clara pasada a negro (ahorra tinta).
    pub print_friendly: bool,
}

/// Exporta un cuaderno (o un PDF con sus anotaciones) a un `.pdf` vectorial sin modificar el original.
pub fn export_notebook_to_pdf(
    out_path: &Path,
    snap: &NotebookSnapshot,
    options: &ExportOptions,
) -> Result<(), String> {
    if options.pages.is_empty() {
        return Err("No hay páginas para exportar".to_string());
    }
    let mut fonts = FontSet::load();
    let source = snap
        .pdf_path
        .as_deref()
        .map(Path::new)
        .filter(|p| p.exists() && options.pages.iter().any(|pg| pg.source.is_some()));

    let mut doc = match source {
        Some(src) => LoDoc::load(src).map_err(|e| format!("No se pudo leer el PDF original: {e}"))?,
        None => LoDoc::with_version("1.5"),
    };
    let src_pages = doc.get_pages();

    let gstates = vec![
        (GS_HIGHLIGHT, doc.add_object(dictionary! {
            "Type" => "ExtGState", "CA" => pen_alpha(2), "ca" => pen_alpha(2), "BM" => "Multiply",
        })),
        (GS_BRUSH, doc.add_object(dictionary! {
            "Type" => "ExtGState", "CA" => pen_alpha(1), "ca" => pen_alpha(1),
        })),
        (GS_FILL, doc.add_object(dictionary! {
            "Type" => "ExtGState", "ca" => SHAPE_FILL_ALPHA,
        })),
    ];

    let pages_id = doc.new_object_id();
    let mut kids = Vec::with_capacity(options.pages.len());
    let mut used_src: HashSet<ObjectId> = HashSet::new();
    // Páginas cuyo diccionario de recursos hay que completar al final (fuentes, estados e imágenes)
    let mut touched: Vec<(ObjectId, Vec<(String, ObjectId)>)> = Vec::new();
    let mut next_img_idx: usize = 1;

    for info in &options.pages {
        let src_page = info
            .source
            .filter(|_| source.is_some())
            .and_then(|i| src_pages.get(&(i + 1)).copied());

        let page_id = if let Some(pid) = src_page {
            let mut dict = resolved_page_dict(&doc, pid);
            dict.set("Parent", pages_id);
            let id = if used_src.insert(pid) {
                doc.objects.insert(pid, Object::Dictionary(dict.clone()));
                pid
            } else {
                // Página duplicada: copia del diccionario (comparte contenido y recursos)
                doc.add_object(dict.clone())
            };
            let (crop, rotate) = page_box_and_rotation(&dict);
            let cm = units_to_user_matrix(crop, rotate, info.width, info.height);
            let mut page_xobjs = Vec::new();
            let ops = overlay_ops(
                &mut doc,
                snap,
                info,
                options,
                &mut fonts,
                &mut page_xobjs,
                &mut next_img_idx,
                cm,
                false,
            );
            if !ops.is_empty() {
                append_overlay(&mut doc, id, ops)?;
                touched.push((id, page_xobjs));
            }
            id
        } else {
            // Hoja en blanco (o página de un PDF que ya no está disponible)
            let k = blank_points_per_unit(info);
            let (w_pt, h_pt) = (info.width * k, info.height * k);
            let cm = [k, 0.0, 0.0, -k, 0.0, h_pt];
            let mut page_xobjs = Vec::new();
            let ops = overlay_ops(
                &mut doc,
                snap,
                info,
                options,
                &mut fonts,
                &mut page_xobjs,
                &mut next_img_idx,
                cm,
                true,
            );
            let bytes = Content { operations: ops }
                .encode()
                .map_err(|e| format!("Error codificando página PDF: {e}"))?;
            let mut stream = Stream::new(dictionary! {}, bytes);
            let _ = stream.compress();
            let content_id = doc.add_object(stream);
            let id = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), w_pt.into(), h_pt.into()],
                "Resources" => dictionary! {},
                "Contents" => content_id,
            });
            touched.push((id, page_xobjs));
            id
        };
        kids.push(Object::Reference(page_id));
    }

    // Recursos compartidos: fuentes (solo las usadas), estados gráficos e imágenes pegadas
    let font_ids = fonts.write_used(&mut doc);
    for (id, xobjs) in touched {
        add_resources(&mut doc, id, &font_ids, &gstates, &xobjs);
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids.clone(),
            "Count" => kids.len() as i64,
        }),
    );

    if source.is_some() {
        let catalog = doc
            .catalog_mut()
            .map_err(|e| format!("PDF sin catálogo válido: {e}"))?;
        catalog.set("Pages", pages_id);
        doc.prune_objects();
    } else {
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
    }

    // Escribimos a un temporal y renombramos: nunca queda un PDF a medio escribir
    let tmp = out_path.with_extension("pdf.part");
    doc.save(&tmp)
        .map_err(|e| format!("No se pudo guardar el PDF exportado: {e}"))?;
    let _ = std::fs::remove_file(out_path);
    std::fs::rename(&tmp, out_path).map_err(|e| format!("No se pudo guardar el PDF exportado: {e}"))?;
    Ok(())
}

/// Las hojas en blanco A4 de los cuadernos usan unidades = puntos; las insertadas en un PDF
/// toman el tamaño de su vecina (en DIPs), así que se convierten a puntos (×0.75).
fn blank_points_per_unit(info: &PageInfo) -> f32 {
    if (info.width - BLANK_PAGE_SIZE.0).abs() < 0.5 && (info.height - BLANK_PAGE_SIZE.1).abs() < 0.5 {
        1.0
    } else {
        0.75
    }
}

/// Copia del diccionario de página con los atributos heredables resueltos
/// (`Resources`, `MediaBox`, `CropBox`, `Rotate`), para poder cambiarle el padre.
fn resolved_page_dict(doc: &LoDoc, page_id: ObjectId) -> Dictionary {
    let mut dict = doc.get_dictionary(page_id).cloned().unwrap_or_default();
    for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
        if dict.has(key) {
            continue;
        }
        let mut parent = dict.get(b"Parent").and_then(|p| p.as_reference()).ok();
        let mut guard = 0;
        while let Some(pid) = parent {
            guard += 1;
            if guard > 32 {
                break;
            }
            let Ok(pd) = doc.get_dictionary(pid) else { break };
            if let Ok(v) = pd.get(key) {
                dict.set(key.to_vec(), v.clone());
                break;
            }
            parent = pd.get(b"Parent").and_then(|p| p.as_reference()).ok();
        }
    }
    dict
}

fn number(o: &Object) -> Option<f32> {
    match o {
        Object::Real(v) => Some(*v),
        Object::Integer(v) => Some(*v as f32),
        _ => None,
    }
}

fn read_box(dict: &Dictionary, key: &[u8]) -> Option<[f32; 4]> {
    let arr = dict.get(key).ok()?.as_array().ok()?;
    if arr.len() < 4 {
        return None;
    }
    let v: Vec<f32> = arr.iter().take(4).filter_map(number).collect();
    if v.len() < 4 {
        return None;
    }
    Some([v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
}

/// Caja visible (CropBox recortada a MediaBox) y rotación normalizada a 0/90/180/270.
fn page_box_and_rotation(dict: &Dictionary) -> ([f32; 4], i32) {
    let media = read_box(dict, b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let crop = read_box(dict, b"CropBox")
        .map(|c| {
            [
                c[0].max(media[0]),
                c[1].max(media[1]),
                c[2].min(media[2]),
                c[3].min(media[3]),
            ]
        })
        .filter(|c| c[2] - c[0] > 1.0 && c[3] - c[1] > 1.0)
        .unwrap_or(media);
    let rotate = dict
        .get(b"Rotate")
        .ok()
        .and_then(number)
        .map(|r| (r as i32).rem_euclid(360) / 90 * 90)
        .unwrap_or(0);
    (crop, rotate)
}

/// Matriz `cm` que lleva coordenadas de pantalla (unidades de página, origen arriba a la izquierda,
/// tal como las muestra Windows con la rotación aplicada) al espacio de usuario del PDF.
fn units_to_user_matrix(crop: [f32; 4], rotate: i32, units_w: f32, units_h: f32) -> [f32; 6] {
    let [x0, y0, x1, y1] = crop;
    let (w, h) = (x1 - x0, y1 - y0);
    let (disp_w, disp_h) = if rotate == 90 || rotate == 270 { (h, w) } else { (w, h) };
    let kx = disp_w / units_w.max(1.0);
    let ky = disp_h / units_h.max(1.0);
    match rotate {
        90 => [0.0, kx, ky, 0.0, x0, y0],
        180 => [-kx, 0.0, 0.0, ky, x1, y0],
        270 => [0.0, -kx, -ky, 0.0, x1, y1],
        _ => [kx, 0.0, 0.0, -ky, x0, y1],
    }
}

/// Agrega el contenido de anotaciones a una página existente, aislando el contenido original con `q … Q`.
fn append_overlay(doc: &mut LoDoc, page_id: ObjectId, ops: Vec<Operation>) -> Result<(), String> {
    let bytes = Content { operations: ops }
        .encode()
        .map_err(|e| format!("Error codificando contenido PDF: {e}"))?;
    let mut stream = Stream::new(dictionary! {}, bytes);
    let _ = stream.compress();
    let stream_id = doc.add_object(stream);
    let q_id = doc.add_object(Stream::new(dictionary! {}, b"q\n".to_vec()));
    let big_q_id = doc.add_object(Stream::new(dictionary! {}, b"\nQ\n".to_vec()));

    let existing = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Contents").ok().cloned());
    let mut parts = vec![Object::Reference(q_id)];
    match existing {
        Some(Object::Reference(id)) => {
            // Puede ser un stream o un arreglo indirecto de streams
            match doc.get_object(id) {
                Ok(Object::Array(arr)) => parts.extend(arr.iter().cloned()),
                _ => parts.push(Object::Reference(id)),
            }
        }
        Some(Object::Array(arr)) => parts.extend(arr),
        _ => {}
    }
    parts.push(Object::Reference(big_q_id));
    parts.push(Object::Reference(stream_id));
    if let Ok(page) = doc.get_dictionary_mut(page_id) {
        page.set("Contents", Object::Array(parts));
    }
    Ok(())
}

/// Agrega fuentes, estados gráficos e imágenes XObject al diccionario de recursos de la página.
fn add_resources(
    doc: &mut LoDoc,
    page_id: ObjectId,
    fonts: &[(&'static str, ObjectId)],
    gstates: &[(&'static str, ObjectId)],
    xobjects: &[(String, ObjectId)],
) {
    let res = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Resources").ok().cloned());
    let res_id = match res {
        Some(Object::Reference(id)) => Some(id),
        _ => None,
    };
    if res_id.is_none() {
        // Recursos directos (o ausentes): los movemos a un objeto propio para editarlos igual
        let dict = match res {
            Some(Object::Dictionary(d)) => d,
            _ => Dictionary::new(),
        };
        let id = doc.add_object(dict);
        if let Ok(page) = doc.get_dictionary_mut(page_id) {
            page.set("Resources", id);
        }
        return add_resources(doc, page_id, fonts, gstates, xobjects);
    }
    let res_id = res_id.unwrap();
    let fonts_owned: Vec<(String, ObjectId)> =
        fonts.iter().map(|(n, id)| ((*n).to_string(), *id)).collect();
    let gs_owned: Vec<(String, ObjectId)> =
        gstates.iter().map(|(n, id)| ((*n).to_string(), *id)).collect();
    for (category, entries) in [
        (&b"Font"[..], fonts_owned.as_slice()),
        (&b"ExtGState"[..], gs_owned.as_slice()),
        (&b"XObject"[..], xobjects),
    ] {
        if entries.is_empty() {
            continue;
        }
        let sub = doc
            .get_dictionary(res_id)
            .ok()
            .and_then(|d| d.get(category).ok().cloned());
        match sub {
            Some(Object::Reference(sub_id)) => {
                if let Ok(d) = doc.get_dictionary_mut(sub_id) {
                    for (name, id) in entries {
                        d.set(name.as_bytes().to_vec(), Object::Reference(*id));
                    }
                }
            }
            other => {
                let mut d = match other {
                    Some(Object::Dictionary(d)) => d,
                    _ => Dictionary::new(),
                };
                for (name, id) in entries {
                    d.set(name.as_bytes().to_vec(), Object::Reference(*id));
                }
                if let Ok(r) = doc.get_dictionary_mut(res_id) {
                    r.set(category.to_vec(), Object::Dictionary(d));
                }
            }
        }
    }
}

fn rgb(hex: u32) -> (f32, f32, f32) {
    (
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    )
}

/// En modo impresión los colores muy claros (tinta blanca sobre hoja oscura) pasan a negro.
fn ink_color(hex: u32, print_friendly: bool) -> (f32, f32, f32) {
    let (r, g, b) = rgb(hex);
    if print_friendly && 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.82 {
        (0.0, 0.0, 0.0)
    } else {
        (r, g, b)
    }
}

fn visible(created: u64, deleted: Option<u64>, rev: u64) -> bool {
    created <= rev && deleted.is_none_or(|d| d > rev)
}

fn op(name: &str, args: Vec<Object>) -> Operation {
    Operation::new(name, args)
}

fn f(v: f32) -> Object {
    Object::Real(v)
}

fn path_polygon(ops: &mut Vec<Operation>, pts: &[(f32, f32)]) {
    if let Some(&(x, y)) = pts.first() {
        ops.push(op("m", vec![f(x), f(y)]));
        for &(x, y) in &pts[1..] {
            ops.push(op("l", vec![f(x), f(y)]));
        }
        ops.push(op("h", vec![]));
    }
}

/// Curva suavizada (Bézier cuadráticas por puntos medios, igual que en pantalla) como cúbicas de PDF.
fn path_smooth(ops: &mut Vec<Operation>, pts: &[PointData]) {
    let n = pts.len();
    if n == 0 {
        return;
    }
    ops.push(op("m", vec![f(pts[0].x), f(pts[0].y)]));
    if n < 3 {
        for p in &pts[1..] {
            ops.push(op("l", vec![f(p.x), f(p.y)]));
        }
        return;
    }
    let mut cur = (pts[0].x, pts[0].y);
    for i in 1..n - 1 {
        let ctrl = (pts[i].x, pts[i].y);
        let end = ((pts[i].x + pts[i + 1].x) * 0.5, (pts[i].y + pts[i + 1].y) * 0.5);
        // Cuadrática → cúbica
        let c1 = (cur.0 + 2.0 / 3.0 * (ctrl.0 - cur.0), cur.1 + 2.0 / 3.0 * (ctrl.1 - cur.1));
        let c2 = (end.0 + 2.0 / 3.0 * (ctrl.0 - end.0), end.1 + 2.0 / 3.0 * (ctrl.1 - end.1));
        ops.push(op("c", vec![f(c1.0), f(c1.1), f(c2.0), f(c2.1), f(end.0), f(end.1)]));
        cur = end;
    }
    let last = pts[n - 1];
    ops.push(op("l", vec![f(last.x), f(last.y)]));
}

fn ellipse_path(ops: &mut Vec<Operation>, cx: f32, cy: f32, rx: f32, ry: f32) {
    let kx = rx * 0.552_284_8;
    let ky = ry * 0.552_284_8;
    ops.push(op("m", vec![f(cx + rx), f(cy)]));
    ops.push(op("c", vec![f(cx + rx), f(cy + ky), f(cx + kx), f(cy + ry), f(cx), f(cy + ry)]));
    ops.push(op("c", vec![f(cx - kx), f(cy + ry), f(cx - rx), f(cy + ky), f(cx - rx), f(cy)]));
    ops.push(op("c", vec![f(cx - rx), f(cy - ky), f(cx - kx), f(cy - ry), f(cx), f(cy - ry)]));
    ops.push(op("c", vec![f(cx + kx), f(cy - ry), f(cx + rx), f(cy - ky), f(cx + rx), f(cy)]));
    ops.push(op("h", vec![]));
}

fn push_pdf_rotation(ops: &mut Vec<Operation>, cx: f32, cy: f32, angle: f32) {
    if angle.abs() < 1e-4 {
        return;
    }
    let (s, c) = angle.sin_cos();
    let tx = cx - cx * c + cy * s;
    let ty = cy - cx * s - cy * c;
    ops.push(op("cm", vec![f(c), f(s), f(-s), f(c), f(tx), f(ty)]));
}

fn gs(name: &str) -> Operation {
    op("gs", vec![Object::Name(name.as_bytes().to_vec())])
}

/// Contenido de una página en unidades de pantalla (la matriz `cm` hace la conversión a puntos).
#[allow(clippy::too_many_arguments)]
fn overlay_ops(
    doc: &mut LoDoc,
    snap: &NotebookSnapshot,
    info: &PageInfo,
    options: &ExportOptions,
    fonts: &mut FontSet,
    page_xobjs: &mut Vec<(String, ObjectId)>,
    next_img_idx: &mut usize,
    cm: [f32; 6],
    blank: bool,
) -> Vec<Operation> {
    let rev = snap.current_rev;
    let page = info.id;
    let images: Vec<&ImageData> = snap
        .images
        .iter()
        .filter(|im| im.page_index == page && visible(im.created_rev, im.deleted_rev, rev))
        .collect();
    let strokes: Vec<&StrokeData> = snap
        .strokes
        .iter()
        .filter(|s| s.page_index == page && visible(s.created_rev, s.deleted_rev, rev))
        .collect();
    let shapes: Vec<&ShapeData> = snap
        .shapes
        .iter()
        .filter(|s| s.page_index == page && visible(s.created_rev, s.deleted_rev, rev))
        .collect();
    let texts: Vec<&TextBoxData> = snap
        .text_boxes
        .iter()
        .filter(|t| t.page_index == page && visible(t.created_rev, t.deleted_rev, rev) && !t.text.trim().is_empty())
        .collect();
    if !blank && images.is_empty() && strokes.is_empty() && shapes.is_empty() && texts.is_empty() {
        return Vec::new();
    }

    let mut ops = vec![op("q", vec![]), op("cm", cm.iter().map(|v| f(*v)).collect())];
    ops.push(op("J", vec![1.into()]));
    ops.push(op("j", vec![1.into()]));

    if blank {
        let paper = if options.print_friendly { PagePaper::Light } else { snap.page_paper };
        let (br, bg, bb) = match paper {
            PagePaper::Dark => rgb(0x141418),
            PagePaper::Light => (1.0, 1.0, 1.0),
        };
        ops.push(op("rg", vec![f(br), f(bg), f(bb)]));
        ops.push(op("re", vec![f(0.0), f(0.0), f(info.width), f(info.height)]));
        ops.push(op("f", vec![]));
        if info.template != PageTemplate::Blank {
            let (lr, lg, lb) = match paper {
                PagePaper::Dark => (0.24, 0.24, 0.28),
                PagePaper::Light => (0.85, 0.85, 0.88),
            };
            let g = info.template.geometry(info.width, info.height);
            ops.push(op("RG", vec![f(lr), f(lg), f(lb)]));
            ops.push(op("rg", vec![f(lr), f(lg), f(lb)]));
            ops.push(op("w", vec![f(0.8)]));
            for ((x1, y1), (x2, y2)) in g.lines {
                ops.push(op("m", vec![f(x1), f(y1)]));
                ops.push(op("l", vec![f(x2), f(y2)]));
            }
            ops.push(op("S", vec![]));
            for (x, y) in g.dots {
                ellipse_path(&mut ops, x, y, 1.1, 1.1);
            }
            ops.push(op("f", vec![]));
        }
    }

    // Imágenes pegadas primero para que las anotaciones queden por encima
    for img in images {
        if let Some((px_w, px_h, rgb_bytes)) = platform::decode_png_rgb(&img.png_bytes) {
            let mut stream = Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => px_w as i64,
                    "Height" => px_h as i64,
                    "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8,
                },
                rgb_bytes,
            );
            let _ = stream.compress();
            let obj_id = doc.add_object(stream);
            let name = format!("GPImg{}", *next_img_idx);
            *next_img_idx += 1;
            page_xobjs.push((name.clone(), obj_id));
            ops.push(op("q", vec![]));
            push_pdf_rotation(&mut ops, img.x + img.w * 0.5, img.y + img.h * 0.5, img.rotation);
            ops.push(op(
                "cm",
                vec![
                    f(img.w),
                    f(0.0),
                    f(0.0),
                    f(-img.h),
                    f(img.x),
                    f(img.y + img.h),
                ],
            ));
            ops.push(op("Do", vec![Object::Name(name.into_bytes())]));
            ops.push(op("Q", vec![]));
        }
    }

    for s in strokes {
        let pts = s.points.as_slice();
        if pts.is_empty() {
            continue;
        }
        let (r, g, b) = ink_color(s.color_hex, options.print_friendly);
        ops.push(op("q", vec![]));
        match s.style {
            2 => ops.push(gs(GS_HIGHLIGHT)),
            1 => ops.push(gs(GS_BRUSH)),
            _ => {}
        }
        let mult = pen_width_multiplier(s.style);
        let (uniform, avg_p) = is_uniform_width(s.style, pts);
        if pts.len() == 1 {
            let rad = s.base_width * mult * pen_pressure_factor(s.style, pts[0].pressure) * 0.5;
            ops.push(op("rg", vec![f(r), f(g), f(b)]));
            ellipse_path(&mut ops, pts[0].x, pts[0].y, rad.max(0.4), rad.max(0.4));
            ops.push(op("f", vec![]));
        } else if uniform {
            ops.push(op("RG", vec![f(r), f(g), f(b)]));
            ops.push(op("w", vec![f((s.base_width * mult * pen_pressure_factor(s.style, avg_p)).max(0.3))]));
            path_smooth(&mut ops, pts);
            ops.push(op("S", vec![]));
        } else {
            // Presión variable: contorno relleno (mismo algoritmo que en pantalla)
            let outline = variable_width_outline(pts, |p| {
                (s.base_width * mult * pen_pressure_factor(s.style, p) * 0.5).max(0.25)
            });
            ops.push(op("rg", vec![f(r), f(g), f(b)]));
            path_polygon(&mut ops, &outline);
            ops.push(op("f", vec![]));
        }
        ops.push(op("Q", vec![]));
    }

    for sh in shapes {
        shape_ops(&mut ops, sh, options.print_friendly);
    }

    if !texts.is_empty() && fonts.available() {
        for tb in texts {
            text_ops(&mut ops, tb, fonts, options.print_friendly);
        }
    }

    ops.push(op("Q", vec![]));
    ops
}

fn shape_ops(ops: &mut Vec<Operation>, sh: &ShapeData, print_friendly: bool) {
    let (r, g, b) = ink_color(sh.color_hex, print_friendly);
    let w = sh.stroke_width.max(0.5);
    let (x1, y1, x2, y2) = (sh.x1, sh.y1, sh.x2, sh.y2);
    let (rx, ry, rw, rh) = (x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs());
    let tri = || {
        if y2 < y1 {
            vec![(rx + rw * 0.5, ry + rh), (rx + rw, ry), (rx, ry)]
        } else {
            vec![(rx + rw * 0.5, ry), (rx + rw, ry + rh), (rx, ry + rh)]
        }
    };

    ops.push(op("q", vec![]));
    if matches!(sh.kind, 2..=4) {
        push_pdf_rotation(ops, rx + rw * 0.5, ry + rh * 0.5, sh.rotation);
    }
    // Relleno translúcido de figuras cerradas
    if let Some(fill) = sh.fill_hex
        && matches!(sh.kind, 2..=4)
    {
        let (fr, fg, fb) = rgb(fill);
        ops.push(op("q", vec![]));
        ops.push(gs(GS_FILL));
        ops.push(op("rg", vec![f(fr), f(fg), f(fb)]));
        match sh.kind {
            2 => ops.push(op("re", vec![f(rx), f(ry), f(rw), f(rh)])),
            3 => ellipse_path(ops, rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5),
            _ => path_polygon(ops, &tri()),
        }
        ops.push(op("f", vec![]));
        ops.push(op("Q", vec![]));
    }

    ops.push(op("RG", vec![f(r), f(g), f(b)]));
    ops.push(op("rg", vec![f(r), f(g), f(b)]));
    ops.push(op("w", vec![f(w)]));
    if sh.dashed {
        ops.push(op("d", vec![Object::Array(vec![f(w * 2.0), f(w * 2.0)]), f(0.0)]));
    }
    match sh.kind {
        0 => {
            ops.push(op("m", vec![f(x1), f(y1)]));
            ops.push(op("l", vec![f(x2), f(y2)]));
            ops.push(op("S", vec![]));
        }
        1 | 5 => {
            let len = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
            let head = (10.0 + w * 2.6).min(len * 0.45);
            let shorten = |ax: f32, ay: f32, bx: f32, by: f32| {
                if len <= head * 0.7 + 0.01 {
                    (bx, by)
                } else {
                    let t = (len - head * 0.7) / len;
                    (ax + (bx - ax) * t, ay + (by - ay) * t)
                }
            };
            let (lx2, ly2) = shorten(x1, y1, x2, y2);
            let (lx1, ly1) = if sh.kind == 5 { shorten(x2, y2, x1, y1) } else { (x1, y1) };
            ops.push(op("m", vec![f(lx1), f(ly1)]));
            ops.push(op("l", vec![f(lx2), f(ly2)]));
            ops.push(op("S", vec![]));
            ops.push(op("d", vec![Object::Array(vec![]), f(0.0)]));
            let head_tri = |ax: f32, ay: f32, bx: f32, by: f32| {
                let ang = (by - ay).atan2(bx - ax);
                let sp = 0.46_f32;
                vec![
                    (bx, by),
                    (bx - head * (ang - sp).cos(), by - head * (ang - sp).sin()),
                    (bx - head * (ang + sp).cos(), by - head * (ang + sp).sin()),
                ]
            };
            if len >= 4.0 {
                path_polygon(ops, &head_tri(x1, y1, x2, y2));
                if sh.kind == 5 {
                    path_polygon(ops, &head_tri(x2, y2, x1, y1));
                }
                ops.push(op("f", vec![]));
            }
        }
        2 => {
            ops.push(op("re", vec![f(rx), f(ry), f(rw), f(rh)]));
            ops.push(op("S", vec![]));
        }
        3 => {
            ellipse_path(ops, rx + rw * 0.5, ry + rh * 0.5, rw * 0.5, rh * 0.5);
            ops.push(op("S", vec![]));
        }
        _ => {
            path_polygon(ops, &tri());
            ops.push(op("S", vec![]));
        }
    }
    ops.push(op("Q", vec![]));
}

/// Texto con los mismos cortes de línea que en pantalla (DirectWrite) y fuente Unicode embebida.
fn text_ops(ops: &mut Vec<Operation>, tb: &TextBoxData, fonts: &mut FontSet, print_friendly: bool) {
    let natural = if tb.width > 0.0 {
        0.0
    } else {
        platform::measure_text(&tb.text, tb.font_size, tb.bold, 0.0).width
    };
    let wrap = text_wrap_width(tb.width, natural);
    let lines = platform::text_lines(&tb.text, tb.font_size, tb.bold, wrap);
    let utf16: Vec<u16> = tb.text.encode_utf16().collect();
    let (r, g, b) = ink_color(tb.color_hex, print_friendly);
    let rotated = tb.rotation.abs() >= 1e-4;
    if rotated {
        let m = platform::measure_text(&tb.text, tb.font_size, tb.bold, wrap);
        let tw = if tb.width > 0.0 { wrap } else { m.width.max(20.0) };
        let th = m.height.max(tb.font_size * 1.33);
        let cx = tb.x + TEXT_PAD + tw * 0.5;
        let cy = tb.y + TEXT_PAD + th * 0.5;
        ops.push(op("q", vec![]));
        push_pdf_rotation(ops, cx, cy, tb.rotation);
    }
    ops.push(op("rg", vec![f(r), f(g), f(b)]));

    let fallback_lines;
    let lines = if lines.is_empty() {
        // Sin DirectWrite (no debería pasar): una línea por párrafo
        let mut start = 0;
        fallback_lines = tb
            .text
            .split('\n')
            .enumerate()
            .map(|(i, l)| {
                let len = l.encode_utf16().count() + 1;
                let line = platform::TextLine {
                    start,
                    len,
                    baseline_y: tb.font_size * (1.0 + 1.33 * i as f32),
                    height: tb.font_size * 1.33,
                };
                start += len;
                line
            })
            .collect::<Vec<_>>();
        &fallback_lines
    } else {
        &lines
    };

    for line in lines {
        let end = (line.start + line.len).min(utf16.len());
        if line.start >= end {
            continue;
        }
        let text = String::from_utf16_lossy(&utf16[line.start..end]);
        let text = text.trim_end_matches(['\n', '\r']);
        if text.trim().is_empty() {
            continue;
        }
        let runs = fonts.encode_runs(text, tb.bold);
        if runs.is_empty() {
            continue;
        }
        let x = tb.x + TEXT_PAD;
        let y = tb.y + TEXT_PAD + line.baseline_y;
        ops.push(op("BT", vec![]));
        // Matriz de texto con eje Y invertido: las letras quedan derechas en coordenadas de pantalla
        ops.push(op("Tm", vec![f(1.0), f(0.0), f(0.0), f(-1.0), f(x), f(y)]));
        for (name, bytes) in runs {
            ops.push(op("Tf", vec![Object::Name(name.as_bytes().to_vec()), f(tb.font_size)]));
            ops.push(op("Tj", vec![hex_string(bytes)]));
        }
        ops.push(op("ET", vec![]));

        if tb.underline || tb.strikethrough {
            let line_w = platform::measure_text(text, tb.font_size, tb.bold, 0.0).width;
            if line_w > 0.5 {
                let lw = (tb.font_size * 0.065).max(0.7);
                ops.push(op("q", vec![]));
                ops.push(op("RG", vec![f(r), f(g), f(b)]));
                ops.push(op("w", vec![f(lw)]));
                if tb.underline {
                    let uy = y + tb.font_size * 0.14;
                    ops.push(op("m", vec![f(x), f(uy)]));
                    ops.push(op("l", vec![f(x + line_w), f(uy)]));
                    ops.push(op("S", vec![]));
                }
                if tb.strikethrough {
                    let sy = y - tb.font_size * 0.30;
                    ops.push(op("m", vec![f(x), f(sy)]));
                    ops.push(op("l", vec![f(x + line_w), f(sy)]));
                    ops.push(op("S", vec![]));
                }
                ops.push(op("Q", vec![]));
            }
        }
    }
    if rotated {
        ops.push(op("Q", vec![]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_maps_corners_for_each_rotation() {
        let crop = [0.0, 0.0, 600.0, 800.0];
        let apply = |m: [f32; 6], u: f32, v: f32| (m[0] * u + m[2] * v + m[4], m[1] * u + m[3] * v + m[5]);
        // Sin rotación: arriba-izquierda de pantalla = (x0, y1)
        let m = units_to_user_matrix(crop, 0, 800.0, 1066.67);
        let (x, y) = apply(m, 0.0, 0.0);
        assert!((x - 0.0).abs() < 0.01 && (y - 800.0).abs() < 0.01);
        // Rotada 90°: la pantalla mide 800×600 pt; arriba-izquierda de pantalla = (x0, y0)
        let m = units_to_user_matrix(crop, 90, 1066.67, 800.0);
        let (x, y) = apply(m, 0.0, 0.0);
        assert!((x - 0.0).abs() < 0.01 && (y - 0.0).abs() < 0.01);
        // y abajo-derecha de pantalla = (x1, y1)
        let (x, y) = apply(m, 1066.67, 800.0);
        assert!((x - 600.0).abs() < 0.1 && (y - 800.0).abs() < 0.1);
    }

    #[test]
    fn exports_blank_notebook_with_unicode_text() {
        let dir = std::env::temp_dir().join(format!("graphite_pdf_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("out.pdf");
        let snap = NotebookSnapshot {
            title: "t".into(),
            page_count: 1,
            current_rev: 1,
            text_boxes: vec![TextBoxData {
                uid: 1,
                page_index: 0,
                x: 10.0,
                y: 10.0,
                text: "Hola año — 漢字 ✓".into(),
                color_hex: 0,
                font_size: 16.0,
                bold: false,
                underline: true,
                strikethrough: false,
                width: 0.0,
                rotation: 0.0,
                created_rev: 1,
                deleted_rev: None,
            }],
            strokes: vec![StrokeData {
                uid: 2,
                page_index: 0,
                color_hex: 0xFFFF00,
                base_width: 3.0,
                style: 2,
                points: std::sync::Arc::new(vec![
                    PointData { x: 10.0, y: 10.0, pressure: 0.5 },
                    PointData { x: 100.0, y: 10.0, pressure: 0.5 },
                ]),
                created_rev: 1,
                deleted_rev: None,
            }],
            ..Default::default()
        };
        let opts = ExportOptions {
            pages: vec![PageInfo::blank(0, PageTemplate::Dotted)],
            print_friendly: false,
        };
        export_notebook_to_pdf(&out, &snap, &opts).unwrap();
        let doc = LoDoc::load(&out).unwrap();
        assert_eq!(doc.get_pages().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exports_reordered_duplicated_and_inserted_pages_over_source_pdf() {
        let dir = std::env::temp_dir().join(format!("graphite_pdf_src_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.pdf");
        // PDF de origen de 2 páginas (generado con el exportador de hojas en blanco)
        let base = NotebookSnapshot { page_count: 2, current_rev: 0, ..Default::default() };
        export_notebook_to_pdf(
            &src,
            &base,
            &ExportOptions {
                pages: vec![PageInfo::blank(0, PageTemplate::Blank), PageInfo::blank(1, PageTemplate::Ruled)],
                print_friendly: false,
            },
        )
        .unwrap();

        let src_page = |id: u32, source: u32| PageInfo {
            id,
            source: Some(source),
            template: PageTemplate::Blank,
            width: 793.3,
            height: 1122.7,
        };
        let snap = NotebookSnapshot {
            pdf_path: Some(src.to_string_lossy().to_string()),
            current_rev: 1,
            strokes: vec![StrokeData {
                uid: 1,
                page_index: 7,
                color_hex: 0xFF0000,
                base_width: 2.0,
                style: 0,
                points: std::sync::Arc::new(vec![
                    PointData { x: 10.0, y: 10.0, pressure: 0.2 },
                    PointData { x: 50.0, y: 30.0, pressure: 0.9 },
                    PointData { x: 90.0, y: 10.0, pressure: 0.4 },
                ]),
                created_rev: 1,
                deleted_rev: None,
            }],
            ..Default::default()
        };
        let out = dir.join("out.pdf");
        let opts = ExportOptions {
            pages: vec![src_page(1, 1), src_page(0, 0), src_page(7, 0), PageInfo::blank(9, PageTemplate::Grid)],
            print_friendly: true,
        };
        export_notebook_to_pdf(&out, &snap, &opts).unwrap();
        let doc = LoDoc::load(&out).unwrap();
        assert_eq!(doc.get_pages().len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
