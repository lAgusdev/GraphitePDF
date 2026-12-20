use std::path::Path;

use graphite_core::{NotebookSnapshot, PagePaper, PageTemplate, ShapeData, StrokeData, TextBoxData};
use lopdf::{
    Document as LoDoc, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};

const A4_W: f32 = 595.0;
const A4_H: f32 = 842.0;

/// Exporta un cuaderno (o un PDF vinculado con sus anotaciones) a un archivo `.pdf` vectorial
/// sin modificar jamás el PDF original.
pub fn export_notebook_to_pdf(out_path: &Path, snap: &NotebookSnapshot) -> Result<(), String> {
    if let Some(pdf_path) = &snap.pdf_path {
        let src = Path::new(pdf_path);
        if src.exists() {
            return export_annotated_pdf(src, out_path, snap);
        }
    }
    export_blank_notebook_pdf(out_path, snap)
}

fn export_annotated_pdf(
    src_pdf: &Path,
    out_path: &Path,
    snap: &NotebookSnapshot,
) -> Result<(), String> {
    let mut doc =
        LoDoc::load(src_pdf).map_err(|e| format!("No se pudo leer el PDF original: {e}"))?;

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });

    let pages: Vec<(u32, ObjectId)> = doc.get_pages().into_iter().collect();
    for (page_num_1based, page_id) in pages {
        let page_idx = page_num_1based.saturating_sub(1);
        let ops = build_page_overlay_ops(snap, page_idx, page_height_of(&doc, page_id), false);
        if ops.is_empty() {
            continue;
        }

        ensure_font_on_page(&mut doc, page_id, font_id);

        let content = Content { operations: ops };
        let bytes = content
            .encode()
            .map_err(|e| format!("Error codificando contenido PDF: {e}"))?;
        let stream_id = doc.add_object(Stream::new(dictionary! {}, bytes));

        // Envolver el contenido existente en q ... Q para no contaminar el estado gráfico
        let q_id = doc.add_object(Stream::new(dictionary! {}, b"q\n".to_vec()));
        let big_q_id = doc.add_object(Stream::new(dictionary! {}, b"\nQ\n".to_vec()));

        if let Ok(page_dict) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
            let new_contents = match page_dict.get(b"Contents").ok().cloned() {
                Some(Object::Reference(existing_id)) => Object::Array(vec![
                    Object::Reference(q_id),
                    Object::Reference(existing_id),
                    Object::Reference(big_q_id),
                    Object::Reference(stream_id),
                ]),
                Some(Object::Array(mut arr)) => {
                    let mut wrapped = Vec::with_capacity(arr.len() + 3);
                    wrapped.push(Object::Reference(q_id));
                    wrapped.append(&mut arr);
                    wrapped.push(Object::Reference(big_q_id));
                    wrapped.push(Object::Reference(stream_id));
                    Object::Array(wrapped)
                }
                _ => Object::Reference(stream_id),
            };
            page_dict.set("Contents", new_contents);
        }
    }

    doc.save(out_path)
        .map_err(|e| format!("No se pudo guardar el PDF exportado: {e}"))?;
    Ok(())
}

fn export_blank_notebook_pdf(out_path: &Path, snap: &NotebookSnapshot) -> Result<(), String> {
    let mut doc = LoDoc::with_version("1.5");
    let pages_id = doc.new_object_id();

    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });

    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "FGraphite" => font_id,
        },
    });

    let count = snap.page_count.max(1);
    let mut kids = Vec::with_capacity(count as usize);

    for page_idx in 0..count {
        let ops = build_page_overlay_ops(snap, page_idx, A4_H, true);
        let content = Content { operations: ops };
        let bytes = content
            .encode()
            .map_err(|e| format!("Error codificando página PDF: {e}"))?;
        let content_id = doc.add_object(Stream::new(dictionary! {}, bytes));

        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), A4_W.into(), A4_H.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }

    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => kids,
        "Count" => count as i64,
    };
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.compress();
    doc.save(out_path)
        .map_err(|e| format!("No se pudo guardar el PDF: {e}"))?;
    Ok(())
}

fn page_height_of(doc: &LoDoc, page_id: ObjectId) -> f32 {
    if let Ok(dict) = doc.get_object(page_id).and_then(|o| o.as_dict())
        && let Ok(Object::Array(arr)) = dict.get(b"MediaBox")
        && arr.len() >= 4
    {
        let y0 = obj_as_f32(&arr[1]).unwrap_or(0.0);
        let y1 = obj_as_f32(&arr[3]).unwrap_or(A4_H);
        let h = (y1 - y0).abs();
        if h > 10.0 {
            return h;
        }
    }
    A4_H
}

fn obj_as_f32(o: &Object) -> Option<f32> {
    match o {
        Object::Real(v) => Some(*v),
        Object::Integer(v) => Some(*v as f32),
        _ => None,
    }
}

fn ensure_font_on_page(doc: &mut LoDoc, page_id: ObjectId, font_id: ObjectId) {
    let existing_res = doc
        .get_object(page_id)
        .and_then(|o| o.as_dict())
        .ok()
        .and_then(|d| d.get(b"Resources").ok().cloned());

    match existing_res {
        Some(Object::Reference(res_id)) => {
            if let Ok(res_dict) = doc.get_object_mut(res_id).and_then(|o| o.as_dict_mut()) {
                if let Ok(Object::Dictionary(font_dict)) = res_dict.get_mut(b"Font") {
                    font_dict.set("FGraphite", Object::Reference(font_id));
                } else {
                    res_dict.set(
                        "Font",
                        dictionary! { "FGraphite" => Object::Reference(font_id) },
                    );
                }
            }
        }
        Some(Object::Dictionary(mut res_dict)) => {
            if let Ok(Object::Dictionary(font_dict)) = res_dict.get_mut(b"Font") {
                font_dict.set("FGraphite", Object::Reference(font_id));
            } else {
                res_dict.set(
                    "Font",
                    dictionary! { "FGraphite" => Object::Reference(font_id) },
                );
            }
            if let Ok(page_dict) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
                page_dict.set("Resources", Object::Dictionary(res_dict));
            }
        }
        _ => {
            if let Ok(page_dict) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
                page_dict.set(
                    "Resources",
                    dictionary! {
                        "Font" => dictionary! { "FGraphite" => Object::Reference(font_id) }
                    },
                );
            }
        }
    }
}

fn hex_to_rgb(hex: u32) -> (f32, f32, f32) {
    (
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    )
}

fn is_visible(created_rev: u64, deleted_rev: Option<u64>, current_rev: u64) -> bool {
    created_rev <= current_rev && deleted_rev.is_none_or(|d| d > current_rev)
}

fn build_page_overlay_ops(
    snap: &NotebookSnapshot,
    page_idx: u32,
    page_h: f32,
    draw_paper_and_template: bool,
) -> Vec<Operation> {
    let mut ops = Vec::new();
    let rev = snap.current_rev;

    if draw_paper_and_template {
        // Fondo de hoja
        let (br, bg, bb) = match snap.page_paper {
            PagePaper::Dark => hex_to_rgb(0x141418),
            PagePaper::Light => (1.0, 1.0, 1.0),
        };
        ops.push(Operation::new("rg", vec![br.into(), bg.into(), bb.into()]));
        ops.push(Operation::new(
            "re",
            vec![0.into(), 0.into(), A4_W.into(), page_h.into()],
        ));
        ops.push(Operation::new("f", vec![]));

        // Plantilla (Rayada / Cuadriculada)
        if snap.page_template != PageTemplate::Blank {
            let (lr, lg, lb) = match snap.page_paper {
                PagePaper::Dark => (0.24_f32, 0.24_f32, 0.28_f32),
                PagePaper::Light => (0.85_f32, 0.85_f32, 0.88_f32),
            };
            ops.push(Operation::new("RG", vec![lr.into(), lg.into(), lb.into()]));
            ops.push(Operation::new("w", vec![0.6_f32.into()]));
            match snap.page_template {
                PageTemplate::Blank => {}
                PageTemplate::Ruled => {
                    let mut py = 64.0_f32;
                    while py <= page_h - 32.0 {
                        let y = page_h - py;
                        ops.push(Operation::new("m", vec![24.0_f32.into(), y.into()]));
                        ops.push(Operation::new(
                            "l",
                            vec![(A4_W - 24.0).into(), y.into()],
                        ));
                        ops.push(Operation::new("S", vec![]));
                        py += 28.0;
                    }
                }
                PageTemplate::Grid => {
                    let step = 24.0_f32;
                    let mut px = step;
                    while px <= A4_W - step * 0.5 {
                        ops.push(Operation::new("m", vec![px.into(), 8.0_f32.into()]));
                        ops.push(Operation::new(
                            "l",
                            vec![px.into(), (page_h - 8.0).into()],
                        ));
                        ops.push(Operation::new("S", vec![]));
                        px += step;
                    }
                    let mut py = step;
                    while py <= page_h - step * 0.5 {
                        let y = page_h - py;
                        ops.push(Operation::new("m", vec![8.0_f32.into(), y.into()]));
                        ops.push(Operation::new(
                            "l",
                            vec![(A4_W - 8.0).into(), y.into()],
                        ));
                        ops.push(Operation::new("S", vec![]));
                        py += step;
                    }
                }
            }
        }
    }

    // Trazos vectoriales
    let page_strokes: Vec<&StrokeData> = snap
        .strokes
        .iter()
        .filter(|s| s.page_index == page_idx && is_visible(s.created_rev, s.deleted_rev, rev))
        .collect();
    let page_shapes: Vec<&ShapeData> = snap
        .shapes
        .iter()
        .filter(|s| s.page_index == page_idx && is_visible(s.created_rev, s.deleted_rev, rev))
        .collect();
    let page_texts: Vec<&TextBoxData> = snap
        .text_boxes
        .iter()
        .filter(|t| t.page_index == page_idx && is_visible(t.created_rev, t.deleted_rev, rev))
        .collect();

    if !draw_paper_and_template
        && page_strokes.is_empty()
        && page_shapes.is_empty()
        && page_texts.is_empty()
    {
        return ops;
    }

    // Line cap = 1 (round), Line join = 1 (round)
    ops.push(Operation::new("J", vec![1.into()]));
    ops.push(Operation::new("j", vec![1.into()]));

    for s in page_strokes {
        if s.points.len() < 2 {
            continue;
        }
        let (r, g, b) = hex_to_rgb(s.color_hex);
        let width_mult = match s.style {
            1 => 1.75, // Brush
            2 => 4.2,  // Highlighter
            _ => 1.0,  // Pen
        };
        ops.push(Operation::new("RG", vec![r.into(), g.into(), b.into()]));
        ops.push(Operation::new(
            "w",
            vec![(s.base_width * width_mult).max(0.5).into()],
        ));
        let p0 = s.points[0];
        ops.push(Operation::new(
            "m",
            vec![p0.x.into(), (page_h - p0.y).into()],
        ));
        for p in &s.points[1..] {
            ops.push(Operation::new(
                "l",
                vec![p.x.into(), (page_h - p.y).into()],
            ));
        }
        ops.push(Operation::new("S", vec![]));
    }

    for sh in page_shapes {
        let (r, g, b) = hex_to_rgb(sh.color_hex);
        ops.push(Operation::new("RG", vec![r.into(), g.into(), b.into()]));
        ops.push(Operation::new("w", vec![sh.stroke_width.max(0.5).into()]));

        let x1 = sh.x1;
        let y1 = page_h - sh.y1;
        let x2 = sh.x2;
        let y2 = page_h - sh.y2;

        match sh.kind {
            0 => {
                // Línea
                ops.push(Operation::new("m", vec![x1.into(), y1.into()]));
                ops.push(Operation::new("l", vec![x2.into(), y2.into()]));
                ops.push(Operation::new("S", vec![]));
            }
            1 => {
                // Flecha
                ops.push(Operation::new("m", vec![x1.into(), y1.into()]));
                ops.push(Operation::new("l", vec![x2.into(), y2.into()]));
                ops.push(Operation::new("S", vec![]));
                let angle = (y2 - y1).atan2(x2 - x1);
                let head = (sh.stroke_width * 4.5).clamp(8.0, 22.0);
                let a1 = angle + 2.6;
                let a2 = angle - 2.6;
                ops.push(Operation::new(
                    "m",
                    vec![(x2 + head * a1.cos()).into(), (y2 + head * a1.sin()).into()],
                ));
                ops.push(Operation::new("l", vec![x2.into(), y2.into()]));
                ops.push(Operation::new(
                    "l",
                    vec![(x2 + head * a2.cos()).into(), (y2 + head * a2.sin()).into()],
                ));
                ops.push(Operation::new("S", vec![]));
            }
            2 => {
                // Rectángulo
                let rx = x1.min(x2);
                let ry = y1.min(y2);
                let rw = (x2 - x1).abs();
                let rh = (y2 - y1).abs();
                ops.push(Operation::new(
                    "re",
                    vec![rx.into(), ry.into(), rw.into(), rh.into()],
                ));
                ops.push(Operation::new("S", vec![]));
            }
            _ => {
                // Círculo / Elipse con 4 curvas Bézier cúbicas (kappa = 0.5522847)
                let cx = (x1 + x2) * 0.5;
                let cy = (y1 + y2) * 0.5;
                let rx = (x2 - x1).abs() * 0.5;
                let ry = (y2 - y1).abs() * 0.5;
                let kx = rx * 0.552_284_8;
                let ky = ry * 0.552_284_8;
                ops.push(Operation::new("m", vec![(cx + rx).into(), cy.into()]));
                ops.push(Operation::new(
                    "c",
                    vec![
                        (cx + rx).into(),
                        (cy + ky).into(),
                        (cx + kx).into(),
                        (cy + ry).into(),
                        cx.into(),
                        (cy + ry).into(),
                    ],
                ));
                ops.push(Operation::new(
                    "c",
                    vec![
                        (cx - kx).into(),
                        (cy + ry).into(),
                        (cx - rx).into(),
                        (cy + ky).into(),
                        (cx - rx).into(),
                        cy.into(),
                    ],
                ));
                ops.push(Operation::new(
                    "c",
                    vec![
                        (cx - rx).into(),
                        (cy - ky).into(),
                        (cx - kx).into(),
                        (cy - ry).into(),
                        cx.into(),
                        (cy - ry).into(),
                    ],
                ));
                ops.push(Operation::new(
                    "c",
                    vec![
                        (cx + kx).into(),
                        (cy - ry).into(),
                        (cx + rx).into(),
                        (cy - ky).into(),
                        (cx + rx).into(),
                        cy.into(),
                    ],
                ));
                ops.push(Operation::new("S", vec![]));
            }
        }
    }

    for tb in page_texts {
        if tb.text.trim().is_empty() {
            continue;
        }
        let (r, g, b) = hex_to_rgb(tb.color_hex);
        ops.push(Operation::new("rg", vec![r.into(), g.into(), b.into()]));
        let line_h = tb.font_size * 1.25;
        for (li, line) in tb.text.lines().enumerate() {
            let y = page_h - tb.y - tb.font_size - (li as f32) * line_h;
            ops.push(Operation::new("BT", vec![]));
            ops.push(Operation::new(
                "Tf",
                vec![Object::Name(b"FGraphite".to_vec()), tb.font_size.into()],
            ));
            ops.push(Operation::new("Td", vec![tb.x.into(), y.into()]));
            ops.push(Operation::new(
                "Tj",
                vec![Object::string_literal(encode_winansi(line))],
            ));
            ops.push(Operation::new("ET", vec![]));
        }
    }

    ops
}

/// Convierte UTF-8 básico (incluyendo tildes y ñ del español) a WinAnsiEncoding para Helvetica PDF.
fn encode_winansi(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| {
            let cp = c as u32;
            if cp <= 0xFF { cp as u8 } else { b'?' }
        })
        .collect()
}
