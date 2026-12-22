use std::cell::{Cell, RefCell};

use windows::{
    Foundation::Numerics::{Matrix3x2, Vector2},
    Win32::{
        Foundation::D2DERR_RECREATE_TARGET,
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_COLOR_F, D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
                    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_WINDING,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
                D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND,
                D2D1_DASH_STYLE_DASH, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LINE_JOIN_ROUND,
                D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
                D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
                ID2D1DeviceContext5, ID2D1PathGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
                ID2D1SvgDocument, Common::D2D_SIZE_F,
            },
            DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            Dxgi::{
                Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice, IDXGISurface, IDXGISwapChain1,
            },
            Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
                WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
            },
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            WinRT::Pdf::{IPdfRendererNative, PDF_RENDER_PARAMS, PdfCreateRenderer},
        },
        UI::{Shell::SHCreateMemStream, WindowsAndMessaging::HICON},
    },
    core::Interface,
};

use crate::{
    image::load_png_bitmap,
    pdf_native::NativePdf,
    text::{TextAlign, with_engine},
};

/// Presupuestos de caché para GPU dedicada (VRAM independiente).
const DEDICATED_PAGE_CACHE_BUDGET: usize = 96 * 1024 * 1024;
const DEDICATED_THUMB_CACHE_BUDGET: usize = 20 * 1024 * 1024;
const DEDICATED_IMAGE_CACHE_BUDGET: usize = 48 * 1024 * 1024;
const DEDICATED_D2D_TEXTURE_BUDGET: u64 = 128 * 1024 * 1024;
const DEDICATED_MAX_PAGE_DIM: f32 = 2400.0;
/// Presupuestos ultra-ajustados para GPU integrada / UMA (todo sale de la RAM del sistema).
const SHARED_PAGE_CACHE_BUDGET: usize = 24 * 1024 * 1024;
const SHARED_THUMB_CACHE_BUDGET: usize = 8 * 1024 * 1024;
const SHARED_IMAGE_CACHE_BUDGET: usize = 12 * 1024 * 1024;
const SHARED_D2D_TEXTURE_BUDGET: u64 = 32 * 1024 * 1024;
const SHARED_MAX_PAGE_DIM: f32 = 1800.0;
/// Límite para la caché de íconos SVG (evita crecimiento sin tope al arrastrar el selector de color).
const MAX_CACHED_SVGS: usize = 96;
/// Máximo de rasterizaciones nuevas por cuadro cuando hay una versión vieja para mostrar mientras tanto.
const MAX_REFINES_PER_FRAME: u32 = 1;
/// Máximo de miniaturas nuevas por cuadro.
const MAX_THUMBS_PER_FRAME: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PageCacheKey {
    doc_id: u64,
    page_index: u32,
    width_px: u32,
    height_px: u32,
}

struct CachedPage {
    key: PageCacheKey,
    bitmap: ID2D1Bitmap1,
    bytes: usize,
    last_frame: u64,
}

struct CachedImage {
    key: u64,
    bitmap: ID2D1Bitmap1,
    bytes: usize,
    last_frame: u64,
}

/// Color RGBA en rango 0.0..=1.0 (tipo seguro para el front).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn from_hex(hex: u32) -> Self {
        Self::from_hex_alpha(hex, 1.0)
    }

    pub const fn from_hex_alpha(hex: u32, alpha: f32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a: alpha,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Clave compacta `0xRRGGBBAA` (para cachés).
    pub fn to_rgba_u32(self) -> u32 {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        (c(self.r) << 24) | (c(self.g) << 16) | (c(self.b) << 8) | c(self.a)
    }

    fn to_d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

/// Rectángulo en píxeles lógicos (DIPs): independiente de la escala DPI del monitor.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x <= o.x + o.w && o.x <= self.x + self.w && self.y <= o.y + o.h && o.y <= self.y + self.h
    }

    pub fn inflate(&self, d: f32) -> Rect {
        Rect {
            x: self.x - d,
            y: self.y - d,
            w: self.w + 2.0 * d,
            h: self.h + 2.0 * d,
        }
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    /// Caja contenedora de un conjunto de puntos.
    pub fn from_points(points: impl IntoIterator<Item = (f32, f32)>) -> Option<Rect> {
        let mut it = points.into_iter();
        let (fx, fy) = it.next()?;
        let (mut x0, mut y0, mut x1, mut y1) = (fx, fy, fx, fy);
        for (x, y) in it {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        Some(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

/// Transformación de coordenadas de página a pantalla: `pantalla = página * escala + desplazamiento`.
#[derive(Debug, Clone, Copy)]
pub struct Transform2D {
    pub sx: f32,
    pub sy: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Transform2D {
    fn to_matrix(self) -> Matrix3x2 {
        Matrix3x2 {
            m11: self.sx,
            m12: 0.0,
            m21: 0.0,
            m22: self.sy,
            m31: self.tx,
            m32: self.ty,
        }
    }
}

/// Geometría vectorial de Direct2D lista para reutilizar entre cuadros (independiente del dispositivo GPU).
#[derive(Clone)]
pub struct Geometry {
    geom: ID2D1PathGeometry,
}

impl std::fmt::Debug for Geometry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Geometry")
    }
}

/// "Mesa de dibujo" segura que recibe `on_paint`.
pub struct Painter<'a> {
    renderer: &'a D2dRenderer,
    dpi: f32,
    width: f32,
    height: f32,
}

impl<'a> Painter<'a> {
    /// Devuelve el tamaño actual de la ventana en píxeles lógicos (DIPs).
    pub fn size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    fn ctx(&self) -> &ID2D1DeviceContext {
        &self.renderer.context
    }

    fn brush(&self, color: Color) -> &ID2D1SolidColorBrush {
        let c = color.to_d2d();
        unsafe {
            self.renderer.brush.SetColor(&c);
        }
        &self.renderer.brush
    }

    pub fn clear(&self, color: Color) {
        let c = color.to_d2d();
        unsafe {
            self.ctx().Clear(Some(&c));
        }
    }

    /// Dibuja el logo incrustado de la app (`icon.ico`) acelerado por GPU.
    pub fn draw_app_logo(&self, dest: Rect) -> bool {
        let Some(bmp) = &self.renderer.app_logo else {
            return false;
        };
        let d = dest.to_d2d();
        unsafe {
            self.ctx()
                .DrawBitmap(bmp, Some(&d), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        true
    }

    pub fn fill_rect(&self, rect: Rect, color: Color) {
        let r = rect.to_d2d();
        unsafe {
            self.ctx().FillRectangle(&r, self.brush(color));
        }
    }

    pub fn fill_rounded_rect(&self, rect: Rect, radius: f32, color: Color) {
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.ctx().FillRoundedRectangle(&rr, self.brush(color));
        }
    }

    pub fn stroke_rounded_rect(&self, rect: Rect, radius: f32, color: Color, stroke_width: f32) {
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.ctx()
                .DrawRoundedRectangle(&rr, self.brush(color), stroke_width, None);
        }
    }

    /// Contorno rectangular punteado o continuo (marco de selección, formas).
    pub fn stroke_rect_styled(&self, rect: Rect, color: Color, stroke_width: f32, dashed: bool) {
        let r = rect.to_d2d();
        let style = if dashed {
            Some(&self.renderer.dash_stroke)
        } else {
            Some(&self.renderer.round_stroke)
        };
        unsafe {
            self.ctx().DrawRectangle(&r, self.brush(color), stroke_width, style);
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, radius: f32, color: Color) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.ctx().FillEllipse(&e, self.brush(color));
        }
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, radius: f32, color: Color, stroke_width: f32) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.ctx().DrawEllipse(&e, self.brush(color), stroke_width, None);
        }
    }

    /// Dibuja el contorno de un círculo/elipse inscrito en `rect`.
    pub fn stroke_ellipse(&self, rect: Rect, color: Color, stroke_width: f32) {
        self.stroke_ellipse_styled(rect, color, stroke_width, false);
    }

    pub fn stroke_ellipse_styled(&self, rect: Rect, color: Color, stroke_width: f32, dashed: bool) {
        let e = D2D1_ELLIPSE {
            point: Vector2 {
                x: rect.x + rect.w * 0.5,
                y: rect.y + rect.h * 0.5,
            },
            radiusX: rect.w * 0.5,
            radiusY: rect.h * 0.5,
        };
        let style = if dashed {
            &self.renderer.dash_stroke
        } else {
            &self.renderer.round_stroke
        };
        unsafe {
            self.ctx().DrawEllipse(&e, self.brush(color), stroke_width, style);
        }
    }

    pub fn fill_ellipse(&self, rect: Rect, color: Color) {
        let e = D2D1_ELLIPSE {
            point: Vector2 {
                x: rect.x + rect.w * 0.5,
                y: rect.y + rect.h * 0.5,
            },
            radiusX: rect.w * 0.5,
            radiusY: rect.h * 0.5,
        };
        unsafe {
            self.ctx().FillEllipse(&e, self.brush(color));
        }
    }

    /// Dibuja un segmento con extremos redondeados (acelerado por GPU).
    pub fn draw_line_round(&self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color) {
        self.draw_line_styled(x1, y1, x2, y2, width, color, false);
    }

    pub fn draw_line_styled(
        &self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: Color,
        dashed: bool,
    ) {
        let style = if dashed {
            &self.renderer.dash_stroke
        } else {
            &self.renderer.round_stroke
        };
        unsafe {
            self.ctx().DrawLine(
                Vector2 { x: x1, y: y1 },
                Vector2 { x: x2, y: y2 },
                self.brush(color),
                width,
                style,
            );
        }
    }

    /// Dibuja una curva suave con interpolación cuadrática de Bézier (puntos medios) en 1 sola pasada GPU.
    pub fn draw_smooth_curve(&self, points: &[(f32, f32)], width: f32, color: Color) {
        if points.len() < 2 {
            return;
        }
        if points.len() == 2 {
            self.draw_line_round(points[0].0, points[0].1, points[1].0, points[1].1, width, color);
            return;
        }
        if let Some(g) = self.build_stroke_path(points, true) {
            unsafe {
                self.ctx()
                    .DrawGeometry(&g.geom, self.brush(color), width, &self.renderer.round_stroke);
            }
        }
    }

    /// Dibuja una polilínea (abierta o cerrada, continua o punteada) en una sola pasada de Direct2D.
    pub fn stroke_polyline(
        &self,
        points: &[(f32, f32)],
        width: f32,
        color: Color,
        closed: bool,
        dashed: bool,
    ) {
        if points.len() < 2 {
            return;
        }
        let Some(g) = self.build_path(&[points.to_vec()], false, closed) else {
            return;
        };
        let style = if dashed {
            &self.renderer.dash_stroke
        } else {
            &self.renderer.round_stroke
        };
        unsafe {
            self.ctx().DrawGeometry(&g.geom, self.brush(color), width, style);
        }
    }

    pub fn draw_polyline_round(&self, points: &[(f32, f32)], width: f32, color: Color) {
        self.stroke_polyline(points, width, color, false, false);
    }

    /// Rellena un polígono cerrado.
    pub fn fill_polygon(&self, points: &[(f32, f32)], color: Color) {
        if points.len() < 3 {
            return;
        }
        if let Some(g) = self.build_path(&[points.to_vec()], true, true) {
            unsafe {
                self.ctx().FillGeometry(&g.geom, self.brush(color), None);
            }
        }
    }

    fn build_path(&self, contours: &[Vec<(f32, f32)>], filled: bool, closed: bool) -> Option<Geometry> {
        let geom = unsafe { self.renderer.factory.CreatePathGeometry() }.ok()?;
        let sink = unsafe { geom.Open() }.ok()?;
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            for c in contours {
                if c.len() < 2 {
                    continue;
                }
                sink.BeginFigure(
                    Vector2 { x: c[0].0, y: c[0].1 },
                    if filled {
                        D2D1_FIGURE_BEGIN_FILLED
                    } else {
                        D2D1_FIGURE_BEGIN_HOLLOW
                    },
                );
                let rest: Vec<Vector2> = c[1..].iter().map(|&(x, y)| Vector2 { x, y }).collect();
                sink.AddLines(&rest);
                sink.EndFigure(if closed {
                    D2D1_FIGURE_END_CLOSED
                } else {
                    D2D1_FIGURE_END_OPEN
                });
            }
            sink.Close().ok()?;
        }
        Some(Geometry { geom: geom.into() })
    }

    /// Construye una geometría rellenable (modo *winding*) a partir de contornos cerrados.
    /// Se guarda en caché por trazo y se reutiliza en cada cuadro con [`Painter::fill_geometry`].
    pub fn build_fill_geometry(&self, contours: &[Vec<(f32, f32)>]) -> Option<Geometry> {
        self.build_path(contours, true, true)
    }

    /// Construye un trazado abierto (opcionalmente suavizado con Bézier cuadráticas por puntos medios).
    pub fn build_stroke_path(&self, points: &[(f32, f32)], smooth: bool) -> Option<Geometry> {
        if points.len() < 2 {
            return None;
        }
        if !smooth || points.len() < 3 {
            return self.build_path(&[points.to_vec()], false, false);
        }
        let geom = unsafe { self.renderer.factory.CreatePathGeometry() }.ok()?;
        let sink = unsafe { geom.Open() }.ok()?;
        unsafe {
            sink.BeginFigure(
                Vector2 {
                    x: points[0].0,
                    y: points[0].1,
                },
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            for i in 1..(points.len() - 1) {
                let ctrl = Vector2 {
                    x: points[i].0,
                    y: points[i].1,
                };
                let mid = Vector2 {
                    x: (points[i].0 + points[i + 1].0) * 0.5,
                    y: (points[i].1 + points[i + 1].1) * 0.5,
                };
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: ctrl,
                    point2: mid,
                });
            }
            let last = points[points.len() - 1];
            sink.AddLine(Vector2 {
                x: last.0,
                y: last.1,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close().ok()?;
        }
        Some(Geometry { geom: geom.into() })
    }

    /// Rellena una geometría cacheada aplicando la transformación página → pantalla.
    pub fn fill_geometry(&self, geometry: &Geometry, xf: Transform2D, color: Color) {
        let m = xf.to_matrix();
        let identity = Matrix3x2::identity();
        unsafe {
            self.ctx().SetTransform(&m);
            self.ctx().FillGeometry(&geometry.geom, self.brush(color), None);
            self.ctx().SetTransform(&identity);
        }
    }

    /// Traza una geometría cacheada; `screen_width` es el grosor final en pantalla (DIPs).
    pub fn stroke_geometry(&self, geometry: &Geometry, xf: Transform2D, screen_width: f32, color: Color) {
        let avg = ((xf.sx.abs() + xf.sy.abs()) * 0.5).max(1e-4);
        let m = xf.to_matrix();
        let identity = Matrix3x2::identity();
        unsafe {
            self.ctx().SetTransform(&m);
            self.ctx().DrawGeometry(
                &geometry.geom,
                self.brush(color),
                screen_width / avg,
                &self.renderer.round_stroke,
            );
            self.ctx().SetTransform(&identity);
        }
    }

    /// Dibuja un ícono SVG (Direct2D nativo) escalado a `rect`. `currentColor` se reemplaza por `color`.
    /// El SVG tiene que ser `'static` (normalmente `include_str!`): se cachea por dirección y color.
    /// Devuelve `false` si el sistema no soporta SVG o el archivo no se pudo leer.
    pub fn draw_svg(&self, svg: &'static str, view_size: f32, rect: Rect, color: Color) -> bool {
        let rgba = color.to_rgba_u32();
        let key = (svg.as_ptr() as usize, rgba);
        let mut cache = self.renderer.svg_cache.borrow_mut();
        if !cache.contains_key(&key) && cache.len() >= MAX_CACHED_SVGS {
            cache.clear();
        }
        let doc = cache
            .entry(key)
            .or_insert_with(|| self.renderer.parse_svg(svg, view_size, color))
            .clone();
        drop(cache);
        let Some(doc) = doc else { return false };
        let Ok(ctx5) = self.ctx().cast::<ID2D1DeviceContext5>() else { return false };
        let scale = (rect.w / view_size).min(rect.h / view_size);
        let ox = rect.x + (rect.w - view_size * scale) * 0.5;
        let oy = rect.y + (rect.h - view_size * scale) * 0.5;
        unsafe {
            let mut prev = Matrix3x2::default();
            self.ctx().GetTransform(&mut prev);
            let local = Matrix3x2 { m11: scale, m12: 0.0, m21: 0.0, m22: scale, m31: ox, m32: oy };
            self.ctx().SetTransform(&(local * prev));
            ctx5.DrawSvgDocument(&doc);
            self.ctx().SetTransform(&prev);
        }
        true
    }

    /// Texto de una línea centrado verticalmente en `rect` (recortado al rectángulo).
    pub fn draw_text(
        &self,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        align: TextAlign,
        color: Color,
    ) {
        let Some(format) = with_engine(|e| e.format(size, bold, align, false)).flatten() else {
            return;
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let d2d_rect = rect.to_d2d();
        unsafe {
            self.ctx().DrawText(
                &utf16,
                &format,
                &d2d_rect,
                self.brush(color),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// Texto multilínea con salto de línea automático (`max_width > 0`) desde el origen `(x, y)`.
    pub fn draw_text_block(
        &self,
        text: &str,
        x: f32,
        y: f32,
        max_width: f32,
        size: f32,
        bold: bool,
        color: Color,
    ) {
        self.draw_text_block_styled(text, x, y, max_width, size, bold, false, false, color);
    }

    /// Texto multilínea con negrita, subrayado y tachado nativos de DirectWrite.
    pub fn draw_text_block_styled(
        &self,
        text: &str,
        x: f32,
        y: f32,
        max_width: f32,
        size: f32,
        bold: bool,
        underline: bool,
        strikethrough: bool,
        color: Color,
    ) {
        if text.is_empty() {
            return;
        }
        let Some(layout) =
            with_engine(|e| e.layout_styled(text, size, bold, underline, strikethrough, max_width))
                .flatten()
        else {
            return;
        };
        unsafe {
            self.ctx().DrawTextLayout(
                Vector2 { x, y },
                &layout,
                self.brush(color),
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }

    /// Ejecuta `draw` aplicando una rotación en radianes alrededor de `(cx, cy)` y restaura la matriz previa.
    pub fn with_rotation(&self, cx: f32, cy: f32, angle_rad: f32, draw: impl FnOnce()) {
        if angle_rad.abs() < 1e-4 {
            draw();
            return;
        }
        let (s, c) = angle_rad.sin_cos();
        let rot = Matrix3x2 {
            m11: c,
            m12: s,
            m21: -s,
            m22: c,
            m31: cx - cx * c + cy * s,
            m32: cy - cx * s - cy * c,
        };
        unsafe {
            let mut prev = Matrix3x2::default();
            self.ctx().GetTransform(&mut prev);
            self.ctx().SetTransform(&(rot * prev));
            draw();
            self.ctx().SetTransform(&prev);
        }
    }

    /// Recorta todo el dibujo posterior al rectángulo dado hasta llamar a [`Painter::pop_clip`].
    pub fn push_clip(&self, rect: Rect) {
        let r = rect.to_d2d();
        unsafe {
            self.ctx().PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn pop_clip(&self) {
        unsafe {
            self.ctx().PopAxisAlignedClip();
        }
    }

    /// Libera las cachés de páginas/miniaturas PDF y suelta el renderizador PDF nativo en GPU.
    pub fn clear_pdf_cache(&self) {
        let mut pages = self.renderer.page_cache.borrow_mut();
        let mut thumbs = self.renderer.thumb_cache.borrow_mut();
        let had_pdf = self.renderer.pdf_pipe.borrow_mut().take().is_some();
        if !pages.is_empty() || !thumbs.is_empty() || had_pdf {
            pages.clear();
            thumbs.clear();
            self.renderer.needs_trim.set(true);
        }
    }

    /// Libera la caché de miniaturas cuando el panel de miniaturas no está visible.
    pub fn clear_thumb_cache(&self) {
        let mut thumbs = self.renderer.thumb_cache.borrow_mut();
        if !thumbs.is_empty() {
            thumbs.clear();
            self.renderer.needs_trim.set(true);
        }
    }

    /// Conserva solo las páginas y miniaturas de los PDFs todavía abiertos y marca trim de GPU.
    pub fn retain_pdf_cache(&self, keep_pdfs: &[&NativePdf]) {
        let mut pages = self.renderer.page_cache.borrow_mut();
        let mut thumbs = self.renderer.thumb_cache.borrow_mut();
        let before = pages.len() + thumbs.len();
        pages.retain(|e| keep_pdfs.iter().any(|p| p.id() == e.key.doc_id));
        thumbs.retain(|e| keep_pdfs.iter().any(|p| p.id() == e.key.doc_id));
        let dropped_pipe = keep_pdfs.is_empty() && self.renderer.pdf_pipe.borrow_mut().take().is_some();
        if pages.len() + thumbs.len() < before || dropped_pipe {
            self.renderer.needs_trim.set(true);
        }
    }

    /// Mientras el usuario hace zoom o desplaza rápido, evita rasterizar páginas nuevas en este cuadro
    /// si existe una versión anterior para estirar (se refinan después, sin trabar la interacción).
    pub fn set_defer_pdf_renders(&self, defer: bool) {
        self.renderer.defer.set(defer);
    }

    /// Renderiza una página PDF usando la caché LRU en GPU (`ID2D1Bitmap1`).
    pub fn draw_pdf_page(&self, pdf: &NativePdf, page_index: u32, dest: Rect) {
        let r = self.renderer;
        let scale = self.dpi / 96.0;
        let raw_w = (dest.w * scale).max(1.0);
        let raw_h = (dest.h * scale).max(1.0);
        let cap_scale = (r.max_page_dim / raw_w.max(raw_h)).min(1.0);
        let width_px = (raw_w * cap_scale).round().max(1.0) as u32;
        let height_px = (raw_h * cap_scale).round().max(1.0) as u32;
        let key = PageCacheKey {
            doc_id: pdf.id(),
            page_index,
            width_px,
            height_px,
        };
        let frame = r.frame.get();

        let exact = {
            let mut cache = r.page_cache.borrow_mut();
            cache.iter_mut().find(|e| e.key == key).map(|e| {
                e.last_frame = frame;
                e.bitmap.clone()
            })
        };

        let bitmap = if let Some(b) = exact {
            b
        } else {
            // Versión vieja (otra resolución) para estirar mientras tanto
            let stale = {
                let mut cache = r.page_cache.borrow_mut();
                cache
                    .iter_mut()
                    .filter(|e| e.key.doc_id == key.doc_id && e.key.page_index == page_index)
                    .max_by_key(|e| e.key.width_px)
                    .map(|e| {
                        e.last_frame = frame;
                        e.bitmap.clone()
                    })
            };
            let budget_left = r.renders_this_frame.get() < MAX_REFINES_PER_FRAME;
            match stale {
                Some(old) if r.defer.get() || !budget_left => {
                    r.pending.set(true);
                    old
                }
                _ => {
                    let Some(bmp) = r.rasterize_pdf_page(pdf, page_index, width_px, height_px) else {
                        return;
                    };
                    r.renders_this_frame.set(r.renders_this_frame.get() + 1);
                    let bytes = (width_px as usize) * (height_px as usize) * 4;
                    let mut cache = r.page_cache.borrow_mut();
                    // Al llegar la versión nítida, descartamos las otras resoluciones de esta página
                    cache.retain(|e| !(e.key.doc_id == key.doc_id && e.key.page_index == page_index));
                    cache.push(CachedPage {
                        key,
                        bitmap: bmp.clone(),
                        bytes,
                        last_frame: frame,
                    });
                    evict_to_budget(&mut cache, r.page_cache_budget, frame);
                    bmp
                }
            }
        };

        let dest_rect = dest.to_d2d();
        unsafe {
            self.ctx().DrawBitmap(
                &bitmap,
                Some(&dest_rect),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
    }

    /// Dibuja una imagen PNG pegada en el cuaderno usando caché LRU en GPU (`ID2D1Bitmap1`).
    pub fn draw_png(&self, cache_key: u64, png_bytes: &[u8], dest: Rect) -> bool {
        let r = self.renderer;
        let frame = r.frame.get();
        let cached = {
            let mut cache = r.image_cache.borrow_mut();
            cache.iter_mut().find(|e| e.key == cache_key).map(|e| {
                e.last_frame = frame;
                e.bitmap.clone()
            })
        };
        let bitmap = match cached {
            Some(b) => b,
            None => {
                let Some(bmp) = load_png_bitmap(&r.context, png_bytes) else {
                    return false;
                };
                let sz = unsafe { bmp.GetPixelSize() };
                let bytes = (sz.width as usize).saturating_mul(sz.height as usize).saturating_mul(4);
                let mut cache = r.image_cache.borrow_mut();
                cache.push(CachedImage {
                    key: cache_key,
                    bitmap: bmp.clone(),
                    bytes,
                    last_frame: frame,
                });
                evict_images_to_budget(&mut cache, r.image_cache_budget, frame);
                bmp
            }
        };
        let d = dest.to_d2d();
        unsafe {
            self.ctx()
                .DrawBitmap(&bitmap, Some(&d), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        true
    }

    /// Dibuja una miniatura de página (caché separada para no expulsar las páginas grandes).
    /// Devuelve `false` si todavía no está lista (se pinta un marcador y se reintenta luego).
    pub fn draw_pdf_thumbnail(&self, pdf: &NativePdf, page_index: u32, dest: Rect) -> bool {
        let r = self.renderer;
        let scale = self.dpi / 96.0;
        let width_px = (dest.w * scale).round().max(1.0) as u32;
        let height_px = (dest.h * scale).round().max(1.0) as u32;
        let key = PageCacheKey {
            doc_id: pdf.id(),
            page_index,
            width_px,
            height_px,
        };
        let frame = r.frame.get();
        let cached = {
            let mut cache = r.thumb_cache.borrow_mut();
            cache.iter_mut().find(|e| e.key == key).map(|e| {
                e.last_frame = frame;
                e.bitmap.clone()
            })
        };
        let bitmap = match cached {
            Some(b) => b,
            None => {
                if r.thumbs_this_frame.get() >= MAX_THUMBS_PER_FRAME {
                    r.pending.set(true);
                    return false;
                }
                let Some(bmp) = r.rasterize_pdf_page(pdf, page_index, width_px, height_px) else {
                    return false;
                };
                r.thumbs_this_frame.set(r.thumbs_this_frame.get() + 1);
                let mut cache = r.thumb_cache.borrow_mut();
                cache.push(CachedPage {
                    key,
                    bitmap: bmp.clone(),
                    bytes: (width_px as usize) * (height_px as usize) * 4,
                    last_frame: frame,
                });
                evict_to_budget(&mut cache, r.thumb_cache_budget, frame);
                bmp
            }
        };
        let d = dest.to_d2d();
        unsafe {
            self.ctx()
                .DrawBitmap(&bitmap, Some(&d), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        true
    }
}

/// Expulsa entradas LRU hasta quedar dentro del presupuesto, sin tocar las usadas en el cuadro actual.
fn evict_to_budget(cache: &mut Vec<CachedPage>, budget: usize, frame: u64) {
    let mut total: usize = cache.iter().map(|e| e.bytes).sum();
    while total > budget {
        let Some((idx, _)) = cache
            .iter()
            .enumerate()
            .filter(|(_, e)| e.last_frame != frame)
            .min_by_key(|(_, e)| e.last_frame)
        else {
            break;
        };
        total -= cache[idx].bytes;
        cache.swap_remove(idx);
    }
}

/// Expulsa imágenes LRU hasta quedar dentro del presupuesto, sin tocar las del cuadro actual.
fn evict_images_to_budget(cache: &mut Vec<CachedImage>, budget: usize, frame: u64) {
    let mut total: usize = cache.iter().map(|e| e.bytes).sum();
    while total > budget {
        let Some((idx, _)) = cache
            .iter()
            .enumerate()
            .filter(|(_, e)| e.last_frame != frame)
            .min_by_key(|(_, e)| e.last_frame)
        else {
            break;
        };
        total -= cache[idx].bytes;
        cache.swap_remove(idx);
    }
}

/// Resultado de dibujar un cuadro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderOutcome {
    Ok,
    /// El dispositivo GPU se perdió (driver reiniciado, GPU cambiada): hay que recrear todo.
    DeviceLost,
}

struct PdfPipe {
    context: ID2D1DeviceContext,
    renderer: IPdfRendererNative,
}

pub(crate) struct D2dRenderer {
    factory: ID2D1Factory1,
    device: ID2D1Device,
    dxgi_device: IDXGIDevice,
    context: ID2D1DeviceContext,
    /// Contexto y renderizador `Windows.Data.Pdf` creados bajo demanda (0 MB en cuadernos sin PDF).
    pdf_pipe: RefCell<Option<PdfPipe>>,
    brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    dash_stroke: ID2D1StrokeStyle,
    app_logo: Option<ID2D1Bitmap1>,
    page_cache: RefCell<Vec<CachedPage>>,
    thumb_cache: RefCell<Vec<CachedPage>>,
    image_cache: RefCell<Vec<CachedImage>>,
    shared_memory_gpu: bool,
    page_cache_budget: usize,
    thumb_cache_budget: usize,
    image_cache_budget: usize,
    max_page_dim: f32,
    /// Documentos SVG ya parseados por (texto fuente, color RGBA). `None` = no se pudo parsear.
    svg_cache: RefCell<std::collections::HashMap<(usize, u32), Option<ID2D1SvgDocument>>>,
    frame: Cell<u64>,
    renders_this_frame: Cell<u32>,
    thumbs_this_frame: Cell<u32>,
    pending: Cell<bool>,
    defer: Cell<bool>,
    needs_trim: Cell<bool>,
}

/// Crea la fábrica de Direct2D (se conserva aunque se pierda el dispositivo: las geometrías cacheadas siguen valiendo).
pub(crate) fn create_factory() -> Result<ID2D1Factory1, String> {
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
        .map_err(|e| format!("D2D1CreateFactory falló: {e}"))
}

impl D2dRenderer {
    pub fn new(
        factory: &ID2D1Factory1,
        dxgi_device: &IDXGIDevice,
        swap_chain: &IDXGISwapChain1,
        dpi: f32,
        icon: HICON,
        shared_memory_gpu: bool,
    ) -> Result<Self, String> {
        let device = unsafe { factory.CreateDevice(dxgi_device) }
            .map_err(|e| format!("CreateDevice D2D falló: {e}"))?;

        let d2d_tex_budget = if shared_memory_gpu {
            SHARED_D2D_TEXTURE_BUDGET
        } else {
            DEDICATED_D2D_TEXTURE_BUDGET
        };
        unsafe {
            device.SetMaximumTextureMemory(d2d_tex_budget);
        }

        let context = unsafe { device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
            .map_err(|e| format!("CreateDeviceContext falló: {e}"))?;

        let initial_color = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let brush = unsafe { context.CreateSolidColorBrush(&initial_color, None) }
            .map_err(|e| format!("CreateSolidColorBrush falló: {e}"))?;

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            ..Default::default()
        };
        let round_stroke: ID2D1StrokeStyle =
            unsafe { factory.CreateStrokeStyle(&stroke_props, None) }
                .map_err(|e| format!("CreateStrokeStyle falló: {e}"))?
                .into();

        let dash_props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_FLAT,
            endCap: D2D1_CAP_STYLE_FLAT,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            dashStyle: D2D1_DASH_STYLE_DASH,
            ..Default::default()
        };
        let dash_stroke: ID2D1StrokeStyle = unsafe { factory.CreateStrokeStyle(&dash_props, None) }
            .map_err(|e| format!("CreateStrokeStyle (dash) falló: {e}"))?
            .into();

        let app_logo = load_logo_bitmap(&context, icon);

        let (page_cache_budget, thumb_cache_budget, image_cache_budget, max_page_dim) =
            if shared_memory_gpu {
                (
                    SHARED_PAGE_CACHE_BUDGET,
                    SHARED_THUMB_CACHE_BUDGET,
                    SHARED_IMAGE_CACHE_BUDGET,
                    SHARED_MAX_PAGE_DIM,
                )
            } else {
                (
                    DEDICATED_PAGE_CACHE_BUDGET,
                    DEDICATED_THUMB_CACHE_BUDGET,
                    DEDICATED_IMAGE_CACHE_BUDGET,
                    DEDICATED_MAX_PAGE_DIM,
                )
            };

        let renderer = Self {
            factory: factory.clone(),
            device,
            dxgi_device: dxgi_device.clone(),
            context,
            pdf_pipe: RefCell::new(None),
            brush,
            round_stroke,
            dash_stroke,
            app_logo,
            page_cache: RefCell::new(Vec::new()),
            thumb_cache: RefCell::new(Vec::new()),
            image_cache: RefCell::new(Vec::new()),
            shared_memory_gpu,
            page_cache_budget,
            thumb_cache_budget,
            image_cache_budget,
            max_page_dim,
            svg_cache: RefCell::new(std::collections::HashMap::new()),
            frame: Cell::new(0),
            renders_this_frame: Cell::new(0),
            thumbs_this_frame: Cell::new(0),
            pending: Cell::new(false),
            defer: Cell::new(false),
            needs_trim: Cell::new(false),
        };
        renderer.attach_swap_chain(swap_chain, dpi)?;
        Ok(renderer)
    }

    pub fn detach_target(&self) {
        unsafe {
            self.context.SetTarget(None);
        }
    }

    pub fn clear_cache(&self) {
        self.page_cache.borrow_mut().clear();
        self.thumb_cache.borrow_mut().clear();
        self.image_cache.borrow_mut().clear();
        self.svg_cache.borrow_mut().clear();
        self.pdf_pipe.borrow_mut().take();
        self.clear_device_resources();
    }

    /// Libera recursos internos de Direct2D (atlas de glifos, superficies temporales, efectos).
    pub fn clear_device_resources(&self) {
        unsafe {
            self.device.ClearResources(0);
        }
    }

    /// Limpieza suave en reposo (3 s sin interacción): en GPUs integradas descarta páginas e
    /// imágenes fuera de pantalla (sin tocar las visibles) y libera buffers temporales de Direct2D.
    pub fn trim_idle(&self) {
        let last = self.frame.get();
        if self.shared_memory_gpu {
            self.page_cache.borrow_mut().retain(|e| e.last_frame == last);
            self.image_cache.borrow_mut().retain(|e| e.last_frame == last);
            // En reposo soltamos el renderizador PDF interno (se recrea en <1 ms al volver a rasterizar)
            self.pdf_pipe.borrow_mut().take();
        }
        self.clear_device_resources();
    }

    fn parse_svg(&self, svg: &str, view_size: f32, color: Color) -> Option<ID2D1SvgDocument> {
        let ctx5 = self.context.cast::<ID2D1DeviceContext5>().ok()?;
        let hex = format!(
            "#{:02X}{:02X}{:02X}",
            (color.r * 255.0).round() as u8,
            (color.g * 255.0).round() as u8,
            (color.b * 255.0).round() as u8
        );
        let mut text = svg.replace("currentColor", &hex);
        if color.a < 0.999 {
            // La opacidad se aplica al ícono entero (no por trazo, para que los cruces no se oscurezcan)
            if let Some(pos) = text.find("<svg") {
                text.insert_str(pos + 4, &format!(" opacity=\"{:.3}\"", color.a));
            }
        }
        let stream = unsafe { SHCreateMemStream(Some(text.as_bytes())) }?;
        unsafe {
            ctx5.CreateSvgDocument(&stream, D2D_SIZE_F { width: view_size, height: view_size })
                .ok()
        }
    }

    /// `true` si en el último cuadro quedaron páginas o miniaturas por refinar.
    pub fn take_pending(&self) -> bool {
        self.pending.replace(false)
    }

    /// `true` si se liberaron cachés GPU y conviene llamar a `IDXGIDevice3::Trim`.
    pub fn take_needs_trim(&self) -> bool {
        self.needs_trim.replace(false)
    }

    pub fn attach_swap_chain(&self, swap_chain: &IDXGISwapChain1, dpi: f32) -> Result<(), String> {
        let surface: IDXGISurface =
            unsafe { swap_chain.GetBuffer(0) }.map_err(|e| e.to_string())?;

        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };

        let bitmap = unsafe { self.context.CreateBitmapFromDxgiSurface(&surface, Some(&props)) }
            .map_err(|e| format!("CreateBitmapFromDxgiSurface falló: {e}"))?;

        unsafe {
            self.context.SetTarget(&bitmap);
            self.context.SetDpi(dpi, dpi);
        }
        Ok(())
    }

    pub fn render(
        &self,
        dpi: f32,
        logical_w: f32,
        logical_h: f32,
        draw: impl FnOnce(&mut Painter),
    ) -> RenderOutcome {
        self.frame.set(self.frame.get() + 1);
        self.renders_this_frame.set(0);
        self.thumbs_this_frame.set(0);
        self.defer.set(false);
        unsafe {
            self.context.BeginDraw();
        }
        let mut painter = Painter {
            renderer: self,
            dpi,
            width: logical_w,
            height: logical_h,
        };
        draw(&mut painter);
        let res = unsafe { self.context.EndDraw(None, None) };
        match res {
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => RenderOutcome::DeviceLost,
            _ => RenderOutcome::Ok,
        }
    }

    fn rasterize_pdf_page(
        &self,
        pdf: &NativePdf,
        page_index: u32,
        width_px: u32,
        height_px: u32,
    ) -> Option<ID2D1Bitmap1> {
        let page = pdf.raw_page(page_index)?;
        let (src_w, src_h) = pdf.page_size(page_index)?;

        let mut pipe_slot = self.pdf_pipe.borrow_mut();
        if pipe_slot.is_none() {
            let context =
                unsafe { self.device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }.ok()?;
            let renderer = unsafe { PdfCreateRenderer(&self.dxgi_device) }.ok()?;
            *pipe_slot = Some(PdfPipe { context, renderer });
        }
        let pipe = pipe_slot.as_ref()?;

        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };

        let bitmap = unsafe {
            pipe.context.CreateBitmap(
                D2D_SIZE_U {
                    width: width_px,
                    height: height_px,
                },
                None,
                0,
                &props,
            )
        }
        .ok()?;

        let white = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let params = PDF_RENDER_PARAMS {
            SourceRect: D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: src_w,
                bottom: src_h,
            },
            DestinationWidth: width_px,
            DestinationHeight: height_px,
            BackgroundColor: D2D_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            IgnoreHighContrast: 1,
        };

        let identity = Matrix3x2::identity();
        unsafe {
            pipe.context.SetTarget(&bitmap);
            pipe.context.SetDpi(96.0, 96.0);
            pipe.context.SetTransform(&identity);
            pipe.context.BeginDraw();
            pipe.context.Clear(Some(&white));
            let _ = pipe
                .renderer
                .RenderPageToDeviceContext(&page, &pipe.context, Some(&params));
            let _ = pipe.context.EndDraw(None, None);
            pipe.context.SetTarget(None);
        }
        let _ = page.Close();

        Some(bitmap)
    }
}

/// Convierte el `HICON` incrustado en el `.exe` a un `ID2D1Bitmap1` usando WIC nativo de Windows 11.
fn load_logo_bitmap(context: &ID2D1DeviceContext, icon: HICON) -> Option<ID2D1Bitmap1> {
    if icon.is_invalid() {
        return None;
    }
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wic_bmp = wic.CreateBitmapFromHICON(icon).ok()?;
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &wic_bmp,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        context.CreateBitmapFromWicBitmap(&converter, None).ok()
    }
}
