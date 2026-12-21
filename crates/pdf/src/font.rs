//! Fuentes TrueType embebidas como Type0/CIDFontType2 (Identity-H) con `ToUnicode`:
//! cualquier carácter Unicode se ve en el PDF y se puede copiar/buscar.

use std::{
    collections::BTreeMap,
    path::PathBuf,
};

use lopdf::{Document as LoDoc, Object, ObjectId, Stream, StringFormat, dictionary};

/// Fuente cargada desde `C:\Windows\Fonts`.
pub struct EmbedFont {
    data: Vec<u8>,
    base_name: String,
    /// glifo → carácter (para `ToUnicode`)
    used: BTreeMap<u16, char>,
}

fn fonts_dir() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
        .join("Fonts")
}

impl EmbedFont {
    /// Carga la primera fuente existente de la lista.
    pub fn load(candidates: &[(&str, &str)]) -> Option<Self> {
        let dir = fonts_dir();
        for (file, name) in candidates {
            if let Ok(data) = std::fs::read(dir.join(file))
                && ttf_parser::Face::parse(&data, 0).is_ok()
            {
                return Some(Self {
                    data,
                    base_name: (*name).to_string(),
                    used: BTreeMap::new(),
                });
            }
        }
        None
    }

    fn face(&self) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(&self.data, 0).expect("fuente validada al cargar")
    }

    pub fn has_glyph(&self, ch: char) -> bool {
        self.face().glyph_index(ch).is_some_and(|g| g.0 != 0)
    }

    /// Codifica texto como identificadores de glifo de 2 bytes (Identity-H) y registra su uso.
    pub fn encode(&mut self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() * 2);
        let mut newly = Vec::new();
        {
            let face = self.face();
            for ch in text.chars() {
                let gid = face.glyph_index(ch).map(|g| g.0).unwrap_or(0);
                out.extend_from_slice(&gid.to_be_bytes());
                if gid != 0 {
                    newly.push((gid, ch));
                }
            }
        }
        for (gid, ch) in newly {
            self.used.entry(gid).or_insert(ch);
        }
        out
    }

    pub fn is_used(&self) -> bool {
        !self.used.is_empty()
    }

    /// Escribe los objetos de la fuente en el documento y devuelve el id del diccionario `Type0`.
    pub fn write(&self, doc: &mut LoDoc) -> ObjectId {
        let face = self.face();
        let upem = face.units_per_em().max(1) as f32;
        let to_pdf = |v: f32| (v * 1000.0 / upem).round() as i64;
        let bbox = face.global_bounding_box();

        let mut file_stream = Stream::new(
            dictionary! { "Length1" => self.data.len() as i64 },
            self.data.clone(),
        );
        let _ = file_stream.compress();
        let file_id = doc.add_object(file_stream);

        let descriptor_id = doc.add_object(dictionary! {
            "Type" => "FontDescriptor",
            "FontName" => Object::Name(self.base_name.as_bytes().to_vec()),
            "Flags" => 32,
            "FontBBox" => vec![
                to_pdf(bbox.x_min as f32).into(),
                to_pdf(bbox.y_min as f32).into(),
                to_pdf(bbox.x_max as f32).into(),
                to_pdf(bbox.y_max as f32).into(),
            ],
            "ItalicAngle" => face.italic_angle() as i64,
            "Ascent" => to_pdf(face.ascender() as f32),
            "Descent" => to_pdf(face.descender() as f32),
            "CapHeight" => to_pdf(face.capital_height().unwrap_or(face.ascender()) as f32),
            "StemV" => 80,
            "FontFile2" => file_id,
        });

        // Anchos solo de los glifos usados: [gid [ancho] gid [ancho] ...]
        let mut widths = Vec::with_capacity(self.used.len() * 2);
        for &gid in self.used.keys() {
            let adv = face.glyph_hor_advance(ttf_parser::GlyphId(gid)).unwrap_or(0) as f32;
            widths.push(Object::Integer(gid as i64));
            widths.push(Object::Array(vec![Object::Integer(to_pdf(adv))]));
        }

        let cid_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "CIDFontType2",
            "BaseFont" => Object::Name(self.base_name.as_bytes().to_vec()),
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal("Identity"),
                "Supplement" => 0,
            },
            "FontDescriptor" => descriptor_id,
            "CIDToGIDMap" => "Identity",
            "DW" => 1000,
            "W" => widths,
        });

        let to_unicode_id = doc.add_object(Stream::new(dictionary! {}, self.to_unicode_cmap()));

        doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => Object::Name(self.base_name.as_bytes().to_vec()),
            "Encoding" => "Identity-H",
            "DescendantFonts" => vec![Object::Reference(cid_id)],
            "ToUnicode" => to_unicode_id,
        })
    }

    fn to_unicode_cmap(&self) -> Vec<u8> {
        let mut s = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
             /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        let entries: Vec<(&u16, &char)> = self.used.iter().collect();
        for chunk in entries.chunks(100) {
            s.push_str(&format!("{} beginbfchar\n", chunk.len()));
            for (gid, ch) in chunk {
                let mut buf = [0u16; 2];
                let units = ch.encode_utf16(&mut buf);
                let hex: String = units.iter().map(|u| format!("{u:04X}")).collect();
                s.push_str(&format!("<{gid:04X}> <{hex}>\n"));
            }
            s.push_str("endbfchar\n");
        }
        s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        s.into_bytes()
    }
}

/// Juego de fuentes para el texto exportado: normal, negrita y respaldo de símbolos.
pub struct FontSet {
    pub regular: Option<EmbedFont>,
    pub bold: Option<EmbedFont>,
    pub symbols: Option<EmbedFont>,
}

/// Nombre de recurso de cada variante dentro de la página.
pub const FONT_REGULAR: &str = "FGrR";
pub const FONT_BOLD: &str = "FGrB";
pub const FONT_SYMBOLS: &str = "FGrS";

impl FontSet {
    pub fn load() -> Self {
        Self {
            regular: EmbedFont::load(&[("segoeui.ttf", "SegoeUI"), ("arial.ttf", "ArialMT")]),
            bold: EmbedFont::load(&[("seguisb.ttf", "SegoeUI-Semibold"), ("segoeuib.ttf", "SegoeUI-Bold"), ("arialbd.ttf", "Arial-BoldMT")]),
            symbols: EmbedFont::load(&[("seguisym.ttf", "SegoeUISymbol")]),
        }
    }

    /// Parte una línea en tramos por fuente (la de símbolos solo para lo que falte en la principal).
    /// Devuelve `(recurso, bytes)` por tramo.
    pub fn encode_runs(&mut self, text: &str, bold: bool) -> Vec<(&'static str, Vec<u8>)> {
        let (main_name, has_main) = if bold && self.bold.is_some() {
            (FONT_BOLD, true)
        } else {
            (FONT_REGULAR, self.regular.is_some())
        };
        if !has_main {
            return Vec::new();
        }
        let mut runs: Vec<(&'static str, String)> = Vec::new();
        for ch in text.chars() {
            let main = if main_name == FONT_BOLD { self.bold.as_ref() } else { self.regular.as_ref() };
            let use_main = ch.is_whitespace() || main.is_some_and(|f| f.has_glyph(ch));
            let name = if use_main || !self.symbols.as_ref().is_some_and(|f| f.has_glyph(ch)) {
                main_name
            } else {
                FONT_SYMBOLS
            };
            match runs.last_mut() {
                Some((n, s)) if *n == name => s.push(ch),
                _ => runs.push((name, ch.to_string())),
            }
        }
        runs.into_iter()
            .filter_map(|(name, s)| {
                let font = match name {
                    FONT_BOLD => self.bold.as_mut(),
                    FONT_SYMBOLS => self.symbols.as_mut(),
                    _ => self.regular.as_mut(),
                }?;
                Some((name, font.encode(&s)))
            })
            .collect()
    }

    /// Escribe las fuentes usadas y devuelve `(recurso, id)` para agregar a las páginas.
    pub fn write_used(&self, doc: &mut LoDoc) -> Vec<(&'static str, ObjectId)> {
        let mut out = Vec::new();
        for (name, font) in [
            (FONT_REGULAR, &self.regular),
            (FONT_BOLD, &self.bold),
            (FONT_SYMBOLS, &self.symbols),
        ] {
            if let Some(f) = font
                && f.is_used()
            {
                out.push((name, f.write(doc)));
            }
        }
        out
    }

    pub fn available(&self) -> bool {
        self.regular.is_some()
    }
}

/// Texto como cadena hexadecimal de PDF.
pub fn hex_string(bytes: Vec<u8>) -> Object {
    Object::String(bytes, StringFormat::Hexadecimal)
}

