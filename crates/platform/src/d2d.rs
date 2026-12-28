use std::{
    cell::{Cell, RefCell},
    sync::{Arc, Weak},
};

use windows::{
    Foundation::Numerics::{Matrix3x2, Vector2},
    Win32::{
        Foundation::D2DERR_RECREATE_TARGET,
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_COLOR_F, D2D_RECT_F, D2D_RECT_U, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_GRADIENT_STOP,
                    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
                    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_WINDING,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LAYER_OPTIONS1_NONE,
                D2D1_LAYER_PARAMETERS1, ID2D1DeviceContext1, ID2D1GeometryRealization,
                D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
                D2D1_BITMAP_OPTIONS_TARGET, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
                D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_MAP_OPTIONS_READ, ID2D1RenderTarget,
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
    image::{load_png_bitmap, png_dimensions},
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
/// Íconos ya convertidos a bitmap (unos 7 KB cada uno con pantalla al 200 %).
const MAX_CACHED_ICONS: usize = 128;
/// Tope de lado (px) para guardar un ícono como bitmap; los más grandes se dibujan directo.
const MAX_ICON_BITMAP_PX: u32 = 160;
/// Íconos nuevos convertidos por cuadro (el resto se dibuja directo ese cuadro).
const MAX_ICON_RASTERS_PER_FRAME: u32 = 12;
/// Tope de trazos con teselado guardado en GPU.
const MAX_REALIZATIONS: usize = 1500;
/// Trazos a la vista a partir de los cuales se guarda el teselado. Con menos no compensa: el driver
/// reserva unos 15 MB fijos y dibujarlos directo ya es barato.
const DENSE_STROKES: u32 = 150;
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
    /// Buffer PNG de origen. Guardar el `Weak` impide que otra imagen reciba la misma dirección
    /// mientras exista la entrada, sin retener los bytes si la imagen se borra.
    source: Weak<Vec<u8>>,
    /// Cada lado del bitmap está dividido por `2^level`.
    level: u32,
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
    /// Contexto donde se dibuja: la ventana o un bitmap auxiliar.
    target: &'a ID2D1DeviceContext,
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
        self.target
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

    /// Rectángulo redondeado con degradado lineal. `stops`: (posición 0..=1, color).
    pub fn fill_rounded_rect_gradient(
        &self,
        rect: Rect,
        radius: f32,
        stops: &[(f32, Color)],
        vertical: bool,
    ) {
        let stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|&(position, color)| D2D1_GRADIENT_STOP { position, color: color.to_d2d() })
            .collect();
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { x: rect.x, y: rect.y },
            endPoint: if vertical {
                Vector2 { x: rect.x, y: rect.y + rect.h }
            } else {
                Vector2 { x: rect.x + rect.w, y: rect.y }
            },
        };
        let rr = D2D1_ROUNDED_RECT { rect: rect.to_d2d(), radiusX: radius, radiusY: radius };
        let rt: &ID2D1RenderTarget = self.ctx();
        unsafe {
            let Ok(collection) =
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            else {
                return;
            };
            if let Ok(brush) = rt.CreateLinearGradientBrush(&props, None, &collection) {
                self.ctx().FillRoundedRectangle(&rr, &brush);
            }
        }
    }

    /// Lee un cuadrado de `side`×`side` píxeles físicos centrado en `(cx, cy)` (DIPs) de lo ya
    /// dibujado en este cuadro, por filas. Los píxeles fuera de la ventana quedan en `None`.
    pub fn read_pixels(&self, cx: f32, cy: f32, side: u32) -> Option<Vec<Option<u32>>> {
        let k = self.dpi / 96.0;
        let half = (side / 2) as i32;
        let (left, top) = ((cx * k).floor() as i32 - half, (cy * k).floor() as i32 - half);
        let mut out = vec![None; (side * side) as usize];
        unsafe {
            // Lo dibujado hasta acá tiene que estar en el bitmap antes de copiarlo
            self.ctx().Flush(None, None).ok()?;
            let source: ID2D1Bitmap1 = self.ctx().GetTarget().ok()?.cast().ok()?;
            let size = source.GetPixelSize();
            let x0 = left.clamp(0, size.width as i32);
            let y0 = top.clamp(0, size.height as i32);
            let x1 = (left + side as i32).clamp(0, size.width as i32);
            let y1 = (top + side as i32).clamp(0, size.height as i32);
            if x1 <= x0 || y1 <= y0 {
                return Some(out);
            }
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: source.GetPixelFormat(),
                dpiX: self.dpi,
                dpiY: self.dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let cpu =
                self.ctx().CreateBitmap(D2D_SIZE_U { width: side, height: side }, None, 0, &props).ok()?;
            let area = D2D_RECT_U {
                left: x0 as u32,
                top: y0 as u32,
                right: x1 as u32,
                bottom: y1 as u32,
            };
            cpu.CopyFromBitmap(None, &source, Some(&area)).ok()?;
            let map = cpu.Map(D2D1_MAP_OPTIONS_READ).ok()?;
            for y in y0..y1 {
                for x in x0..x1 {
                    // Dentro de `area`, que entra entera en el bitmap mapeado (BGRA de 32 bits)
                    let p = map.bits.add((y - y0) as usize * map.pitch as usize + (x - x0) as usize * 4);
                    let (b, g, r) = (*p as u32, *p.add(1) as u32, *p.add(2) as u32);
                    out[((y - top) * side as i32 + (x - left)) as usize] = Some(r << 16 | g << 8 | b);
                }
            }
            let _ = cpu.Unmap();
        }
        Some(out)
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
        if !self.draw_realized(geometry, xf, None, color) {
            self.fill_geometry_once(geometry, xf, color);
        }
    }

    /// Igual que [`Painter::fill_geometry`] para geometrías que se descartan después de este cuadro.
    pub fn fill_geometry_once(&self, geometry: &Geometry, xf: Transform2D, color: Color) {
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
        if !self.draw_realized(geometry, xf, Some(screen_width), color) {
            self.stroke_geometry_once(geometry, xf, screen_width, color);
        }
    }

    /// Igual que [`Painter::stroke_geometry`] para geometrías que se descartan después de este cuadro.
    pub fn stroke_geometry_once(&self, geometry: &Geometry, xf: Transform2D, screen_width: f32, color: Color) {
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

    /// Dibuja con el teselado guardado en GPU. `false` = todavía no hay: dibujar directo.
    fn draw_realized(&self, geometry: &Geometry, xf: Transform2D, screen_width: Option<f32>, color: Color) -> bool {
        let r = self.renderer;
        r.strokes_this_frame.set(r.strokes_this_frame.get() + 1);
        if !r.dense.get() {
            return false;
        }
        let px = self.dpi / 96.0;
        // El grosor de un trazado solo se puede hornear si la escala es pareja en ambos ejes
        if screen_width.is_some() && (xf.sx - xf.sy).abs() > 1e-3 * xf.sx.abs() {
            return false;
        }
        let Some((ctx1, ready)) = self.renderer.realization(
            self.ctx(),
            geometry,
            (xf.sx * px, xf.sy * px),
            screen_width.map(|w| w * px),
        ) else {
            return false;
        };
        // El teselado ya está en píxeles: solo falta ubicarlo
        let place = Matrix3x2 { m11: 1.0 / px, m12: 0.0, m21: 0.0, m22: 1.0 / px, m31: xf.tx, m32: xf.ty };
        unsafe {
            self.ctx().SetTransform(&place);
            ctx1.DrawGeometryRealization(&ready, self.brush(color));
            self.ctx().SetTransform(&Matrix3x2::identity());
        }
        true
    }

    /// Dibuja `draw` como un solo grupo translúcido: lo que se superpone adentro no se oscurece.
    pub fn with_opacity(&self, bounds: Rect, opacity: f32, draw: impl FnOnce()) {
        if opacity >= 0.999 {
            draw();
            return;
        }
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: bounds.to_d2d(),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity,
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            ..Default::default()
        };
        unsafe {
            self.ctx().PushLayer(&params, None);
            draw();
            self.ctx().PopLayer();
        }
    }

    /// Muestra una capa del tamaño de la ventana que solo se vuelve a dibujar cuando cambia `key`.
    /// Llamar sin recortes activos. Devuelve `false` si no se pudo crear: hay que dibujar directo.
    pub fn draw_static_layer(&self, key: &[u64], draw: impl FnOnce(&Painter)) -> bool {
        let r = self.renderer;
        let frame = r.frame.get();
        let size = (
            (self.width * self.dpi / 96.0).round().max(1.0) as u32,
            (self.height * self.dpi / 96.0).round().max(1.0) as u32,
        );
        let mut slot = r.static_layer.borrow_mut().take();
        if slot.as_ref().is_some_and(|l| l.size != size || l.dpi != self.dpi) {
            slot = None;
        }
        let Some(mut layer) = slot.or_else(|| r.create_static_layer(size, self.dpi)) else {
            return false;
        };
        if layer.key.as_deref() != Some(key) {
            let pending_before = r.pending.replace(false);
            let sub = Painter {
                renderer: r,
                target: &layer.context,
                dpi: self.dpi,
                width: self.width,
                height: self.height,
            };
            let done = unsafe {
                layer.context.SetTransform(&Matrix3x2::identity());
                layer.context.BeginDraw();
                draw(&sub);
                layer.context.EndDraw(None, None)
            };
            // Con páginas PDF todavía por refinar, la capa se rehace en el próximo cuadro
            let still_pending = r.pending.get();
            r.pending.set(pending_before || still_pending);
            if done.is_err() {
                return false;
            }
            layer.key = (!still_pending).then(|| key.to_vec());
        }
        layer.last_frame = frame;
        unsafe {
            self.ctx().DrawBitmap(
                &layer.bitmap,
                None,
                1.0,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
                None,
            );
        }
        *r.static_layer.borrow_mut() = Some(layer);
        true
    }

    /// Dibuja un ícono SVG (Direct2D nativo) escalado a `rect`. `currentColor` se reemplaza por `color`.
    /// El SVG tiene que ser `'static` (normalmente `include_str!`): se cachea por dirección y color.
    /// Devuelve `false` si el sistema no soporta SVG o el archivo no se pudo leer.
    pub fn draw_svg(&self, svg: &'static str, view_size: f32, rect: Rect, color: Color) -> bool {
        if self.draw_icon_bitmap(svg, view_size, rect, color) {
            return true;
        }
        self.draw_svg_direct(svg, view_size, rect, color)
    }

    /// Dibuja el ícono desde su bitmap (lo crea la primera vez). `false` = dibujarlo directo.
    fn draw_icon_bitmap(&self, svg: &'static str, view_size: f32, rect: Rect, color: Color) -> bool {
        let r = self.renderer;
        let px = self.dpi / 96.0;
        let side = rect.w.min(rect.h);
        let side_px = (side * px).round();
        if side_px < 1.0 || side_px > MAX_ICON_BITMAP_PX as f32 {
            return false;
        }
        // Con rotaciones o escalas activas el bitmap no quedaría nítido
        let mut m = Matrix3x2::default();
        unsafe { self.ctx().GetTransform(&mut m) };
        if m != Matrix3x2::identity() {
            return false;
        }
        // La opacidad se aplica al copiar: así las animaciones no crean un bitmap por cuadro
        let solid = color.with_alpha(1.0);
        let key = (svg.as_ptr() as usize, solid.to_rgba_u32(), side_px as u32, self.dpi.to_bits());
        let cached = r.icon_cache.borrow().get(&key).cloned();
        let bitmap = match cached {
            Some(b) => b,
            None => {
                if r.icons_this_frame.get() >= MAX_ICON_RASTERS_PER_FRAME {
                    return false;
                }
                r.icons_this_frame.set(r.icons_this_frame.get() + 1);
                let Some(b) = r.rasterize_icon(svg, view_size, side_px as u32, self.dpi, solid) else {
                    return false;
                };
                let mut cache = r.icon_cache.borrow_mut();
                if cache.len() >= MAX_CACHED_ICONS {
                    cache.clear();
                }
                cache.insert(key, b.clone());
                b
            }
        };
        // Alineado al píxel para que se vea nítido
        let x = ((rect.x + (rect.w - side) * 0.5) * px).round() / px;
        let y = ((rect.y + (rect.h - side) * 0.5) * px).round() / px;
        let dest = Rect { x, y, w: side_px / px, h: side_px / px }.to_d2d();
        unsafe {
            self.ctx()
                .DrawBitmap(&bitmap, Some(&dest), color.a, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        true
    }

    fn draw_svg_direct(&self, svg: &'static str, view_size: f32, rect: Rect, color: Color) -> bool {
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
        if let Some(layout) =
            with_engine(|e| e.label_layout(text, size, bold, align, rect.w, rect.h)).flatten()
        {
            unsafe {
                self.ctx().DrawTextLayout(
                    Vector2 { x: rect.x, y: rect.y },
                    &layout,
                    self.brush(color),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
            return;
        }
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
    /// Se decodifica a la resolución que hace falta para `dest`, no a la original.
    pub fn draw_png(&self, png: &Arc<Vec<u8>>, dest: Rect) -> bool {
        let r = self.renderer;
        let frame = r.frame.get();
        let level = image_level(png, dest, self.dpi / 96.0);
        // La mejor es la más chica que alcanza; si no hay, una borrosa sirve mientras tanto
        let (cached, sharp) = {
            let mut cache = r.image_cache.borrow_mut();
            let best = cache
                .iter_mut()
                .filter(|e| std::ptr::eq(e.source.as_ptr(), Arc::as_ptr(png)))
                .min_by_key(|e| (e.level > level, e.level.abs_diff(level)));
            match best {
                Some(e) => {
                    e.last_frame = frame;
                    (Some(e.bitmap.clone()), e.level <= level)
                }
                None => (None, false),
            }
        };
        let busy = r.defer.get() || r.renders_this_frame.get() >= MAX_REFINES_PER_FRAME;
        let bitmap = match cached {
            Some(b) if sharp => b,
            Some(b) if busy => {
                r.pending.set(true);
                b
            }
            _ => {
                let Some(bmp) = load_png_bitmap(&r.context, png, level) else {
                    return false;
                };
                r.renders_this_frame.set(r.renders_this_frame.get() + 1);
                let sz = unsafe { bmp.GetPixelSize() };
                let bytes = (sz.width as usize).saturating_mul(sz.height as usize).saturating_mul(4);
                let mut cache = r.image_cache.borrow_mut();
                // Afuera las versiones más chicas de esta imagen y las imágenes que ya no existen
                cache.retain(|e| {
                    e.source.strong_count() > 0 && !std::ptr::eq(e.source.as_ptr(), Arc::as_ptr(png))
                });
                cache.push(CachedImage {
                    source: Arc::downgrade(png),
                    level,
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

/// Cuántas veces se puede dividir por 2 cada lado de la imagen sin perder nitidez en `dest`.
fn image_level(png: &[u8], dest: Rect, scale: f32) -> u32 {
    let Some((w, h)) = png_dimensions(png) else { return 0 };
    let (need_w, need_h) = (dest.w * scale, dest.h * scale);
    let mut level = 0;
    while level < 8 && (w >> (level + 1)) as f32 >= need_w && (h >> (level + 1)) as f32 >= need_h {
        level += 1;
    }
    level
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

/// Bitmap del tamaño de la ventana con lo que no cambia mientras se escribe.
struct StaticLayer {
    context: ID2D1DeviceContext,
    bitmap: ID2D1Bitmap1,
    size: (u32, u32),
    dpi: f32,
    /// `None` = el contenido no sirve para el próximo cuadro.
    key: Option<Vec<u64>>,
    last_frame: u64,
}

/// Teselado de una geometría guardado en GPU para una escala y un grosor dados.
struct Realization {
    /// Mantiene viva la geometría: su dirección es parte de la clave y no se puede reutilizar.
    _geom: ID2D1PathGeometry,
    ready: Option<ID2D1GeometryRealization>,
    last_frame: u64,
}

/// Dirección de la geometría, escala en X e Y y grosor (`u32::MAX` = relleno).
type RealizationKey = (usize, u32, u32, u32);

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
    /// Íconos en bitmap por (texto fuente, color sin alfa, lado en px, DPI).
    icon_cache: RefCell<std::collections::HashMap<(usize, u32, u32, u32), ID2D1Bitmap1>>,
    icon_context: RefCell<Option<ID2D1DeviceContext>>,
    icons_this_frame: Cell<u32>,
    static_layer: RefCell<Option<StaticLayer>>,
    realizations: RefCell<std::collections::HashMap<RealizationKey, Realization>>,
    /// Último cuadro en que se purgaron teselados por llegar al tope.
    realizations_pruned: Cell<u64>,
    /// Trazos dibujados en el cuadro actual y si la vista se considera densa.
    strokes_this_frame: Cell<u32>,
    dense: Cell<bool>,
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
            icon_cache: RefCell::new(std::collections::HashMap::new()),
            icon_context: RefCell::new(None),
            icons_this_frame: Cell::new(0),
            static_layer: RefCell::new(None),
            realizations: RefCell::new(std::collections::HashMap::new()),
            realizations_pruned: Cell::new(0),
            strokes_this_frame: Cell::new(0),
            dense: Cell::new(false),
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
        self.icon_cache.borrow_mut().clear();
        self.icon_context.borrow_mut().take();
        self.static_layer.borrow_mut().take();
        self.realizations.borrow_mut().clear();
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
        // Lápiz apoyado y quieto: la capa tapa a las páginas, que siguen en uso aunque no se redibujen
        if self
            .static_layer
            .borrow()
            .as_ref()
            .is_some_and(|l| l.last_frame == last)
        {
            return;
        }
        self.static_layer.borrow_mut().take();
        self.realizations.borrow_mut().retain(|_, e| e.last_frame == last);
        self.icon_context.borrow_mut().take();
        let shared = self.shared_memory_gpu;
        self.image_cache
            .borrow_mut()
            .retain(|e| e.source.strong_count() > 0 && (!shared || e.last_frame == last));
        if shared {
            self.page_cache.borrow_mut().retain(|e| e.last_frame == last);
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
        self.icons_this_frame.set(0);
        self.strokes_this_frame.set(0);
        self.defer.set(false);
        unsafe {
            self.context.BeginDraw();
        }
        let mut painter = Painter {
            renderer: self,
            target: &self.context,
            dpi,
            width: logical_w,
            height: logical_h,
        };
        draw(&mut painter);
        let res = unsafe { self.context.EndDraw(None, None) };
        self.update_density();
        match res {
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => RenderOutcome::DeviceLost,
            _ => RenderOutcome::Ok,
        }
    }

    /// Bitmap vacío donde se puede dibujar y que después se copia a la ventana.
    fn target_bitmap(&self, ctx: &ID2D1DeviceContext, w: u32, h: u32, dpi: f32) -> Option<ID2D1Bitmap1> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        unsafe { ctx.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &props) }.ok()
    }

    /// Decide si vale la pena guardar teselados en los próximos cuadros.
    fn update_density(&self) {
        let frame = self.frame.get();
        // Con la capa estática casi no se dibujan trazos: ese cuadro no dice nada de la página
        if self.static_layer.borrow().as_ref().is_some_and(|l| l.last_frame == frame) {
            return;
        }
        let count = self.strokes_this_frame.get();
        if count >= DENSE_STROKES {
            self.dense.set(true);
        } else if count < DENSE_STROKES / 2 && self.dense.replace(false) {
            self.realizations.borrow_mut().clear();
        }
    }

    fn create_static_layer(&self, size: (u32, u32), dpi: f32) -> Option<StaticLayer> {
        let context =
            unsafe { self.device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }.ok()?;
        let bitmap = self.target_bitmap(&context, size.0, size.1, dpi)?;
        unsafe {
            context.SetTarget(&bitmap);
            context.SetDpi(dpi, dpi);
        }
        Some(StaticLayer { context, bitmap, size, dpi, key: None, last_frame: 0 })
    }

    fn rasterize_icon(
        &self,
        svg: &'static str,
        view_size: f32,
        side_px: u32,
        dpi: f32,
        color: Color,
    ) -> Option<ID2D1Bitmap1> {
        let mut slot = self.icon_context.borrow_mut();
        if slot.is_none() {
            *slot = unsafe { self.device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }.ok();
        }
        let ctx = slot.as_ref()?;
        let bitmap = self.target_bitmap(ctx, side_px, side_px, dpi)?;
        let side = side_px as f32 * 96.0 / dpi;
        let sub = Painter { renderer: self, target: ctx, dpi, width: side, height: side };
        unsafe {
            ctx.SetTarget(&bitmap);
            ctx.SetDpi(dpi, dpi);
            ctx.SetTransform(&Matrix3x2::identity());
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            let drawn =
                sub.draw_svg_direct(svg, view_size, Rect { x: 0.0, y: 0.0, w: side, h: side }, color);
            let ended = ctx.EndDraw(None, None);
            ctx.SetTarget(None);
            (drawn && ended.is_ok()).then_some(bitmap)
        }
    }

    /// Teselado guardado de `geometry`, o `None` si conviene dibujarla directo. Se crea recién la
    /// segunda vez que aparece con la misma escala: durante un gesto de zoom no se guarda nada.
    fn realization(
        &self,
        ctx: &ID2D1DeviceContext,
        geometry: &Geometry,
        (sx, sy): (f32, f32),
        stroke_width: Option<f32>,
    ) -> Option<(ID2D1DeviceContext1, ID2D1GeometryRealization)> {
        let frame = self.frame.get();
        let key = (
            geometry.geom.as_raw() as usize,
            sx.to_bits(),
            sy.to_bits(),
            stroke_width.map_or(u32::MAX, f32::to_bits),
        );
        let mut cache = self.realizations.borrow_mut();
        if let Some(e) = cache.get_mut(&key) {
            let seen_before = e.last_frame != frame;
            e.last_frame = frame;
            let ctx1 = ctx.cast::<ID2D1DeviceContext1>().ok()?;
            if e.ready.is_none() && seen_before {
                // Se escala antes de teselar: el suavizado de bordes tiene que medirse en píxeles
                let m = Matrix3x2 { m11: sx, m12: 0.0, m21: 0.0, m22: sy, m31: 0.0, m32: 0.0 };
                const TOLERANCE_PX: f32 = 0.25;
                e.ready = unsafe {
                    self.factory
                        .CreateTransformedGeometry(&geometry.geom, &m)
                        .and_then(|g| match stroke_width {
                            None => ctx1.CreateFilledGeometryRealization(&g, TOLERANCE_PX),
                            Some(w) => ctx1.CreateStrokedGeometryRealization(
                                &g,
                                TOLERANCE_PX,
                                w,
                                &self.round_stroke,
                            ),
                        })
                }
                .ok();
            }
            return e.ready.clone().map(|r| (ctx1, r));
        }
        if cache.len() >= MAX_REALIZATIONS {
            if self.realizations_pruned.replace(frame) == frame {
                return None;
            }
            cache.retain(|_, e| e.last_frame + 1 >= frame);
            if cache.len() >= MAX_REALIZATIONS {
                return None;
            }
        }
        cache.insert(key, Realization { _geom: geometry.geom.clone(), ready: None, last_frame: frame });
        None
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice},
            Dxgi::{
                Common::DXGI_SAMPLE_DESC, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2,
            },
        },
    };

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 4h16v16H4z" fill="currentColor"/></svg>"#;
    const W: u32 = 1200;
    const H: u32 = 900;

    /// Renderizador real sin ventana (swap chain de composición), con GPU o por software.
    fn renderer(warp: bool) -> D2dRenderer {
        unsafe {
            let mut dev = None;
            D3D11CreateDevice(
                None,
                if warp { D3D_DRIVER_TYPE_WARP } else { D3D_DRIVER_TYPE_HARDWARE },
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            )
            .unwrap();
            let dxgi: IDXGIDevice = dev.as_ref().unwrap().cast().unwrap();
            let factory: IDXGIFactory2 = dxgi.GetAdapter().unwrap().GetParent().unwrap();
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: W,
                Height: H,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                ..Default::default()
            };
            let sc = factory.CreateSwapChainForComposition(&dxgi, &desc, None).unwrap();
            D2dRenderer::new(&create_factory().unwrap(), &dxgi, &sc, 96.0, HICON::default(), true).unwrap()
        }
    }

    fn frame(r: &D2dRenderer, draw: impl FnOnce(&Painter)) -> Vec<u8> {
        assert!(matches!(r.render(96.0, W as f32, H as f32, |p| draw(p)), RenderOutcome::Ok));
        read(r)
    }

    fn read(r: &D2dRenderer) -> Vec<u8> {
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let cpu = r
                .context
                .CreateBitmap(D2D_SIZE_U { width: W, height: H }, None, 0, &props)
                .unwrap();
            cpu.CopyFromBitmap(None, &r.context.GetTarget().unwrap().cast::<ID2D1Bitmap1>().unwrap(), None)
                .unwrap();
            let map = cpu.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let mut out = Vec::with_capacity((W * H * 4) as usize);
            for y in 0..H as usize {
                out.extend_from_slice(std::slice::from_raw_parts(
                    map.bits.add(y * map.pitch as usize),
                    W as usize * 4,
                ));
            }
            cpu.Unmap().unwrap();
            out
        }
    }

    /// (mayor diferencia de un canal, cantidad de canales que difieren en más de 40)
    fn diff(a: &[u8], b: &[u8]) -> (u8, usize) {
        let d = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y));
        (d.clone().max().unwrap(), d.filter(|&v| v > 40).count())
    }

    #[test]
    fn eyedropper_reads_the_exact_pixel() {
        let r = renderer(true);
        r.render(96.0, W as f32, H as f32, |p| {
            p.clear(Color::from_hex(0xFFFFFF));
            p.fill_rect(Rect { x: 100.0, y: 50.0, w: 1.0, h: 1.0 }, Color::from_hex(0x12AB9F));
            let px = p.read_pixels(100.5, 50.5, 5).unwrap();
            assert_eq!(px[12], Some(0x12AB9F));
            assert!(px.iter().enumerate().all(|(i, c)| i == 12 || *c == Some(0xFFFFFF)));
            // En la esquina de la ventana, lo de afuera no tiene color
            let corner = p.read_pixels(0.5, 0.5, 5).unwrap();
            assert_eq!(corner[12], Some(0xFFFFFF));
            assert_eq!((corner[0], corner[11]), (None, None));
            assert!(p.read_pixels(-50.0, -50.0, 5).unwrap().iter().all(|c| c.is_none()));
        });
    }

    fn wave(k: usize) -> Vec<(f32, f32)> {
        (0..60)
            .map(|i| {
                let t = i as f32;
                (20.0 + t * 6.0, 30.0 + (k % 40) as f32 * 14.0 + (t * 0.5 + k as f32).sin() * 9.0)
            })
            .collect()
    }

    fn ribbon(k: usize) -> Vec<(f32, f32)> {
        let w = wave(k);
        let mut out: Vec<_> = w.iter().map(|p| (p.0, p.1 - 1.3)).collect();
        out.extend(w.iter().rev().map(|p| (p.0, p.1 + 1.3)));
        out
    }

    #[test]
    fn realized_strokes_look_like_direct_ones() {
        for warp in [true, false] {
            let r = renderer(warp);
            let (mut fill, mut path) = (None, None);
            r.render(96.0, W as f32, H as f32, |p| {
                fill = p.build_fill_geometry(&[ribbon(3)]);
                path = p.build_stroke_path(&wave(12), true);
            });
            let (fill, path) = (fill.unwrap(), path.unwrap());
            for (s, a) in [(0.37, 1.0), (0.7, 1.0), (1.0, 1.0), (1.5, 1.0), (1.0, 0.35), (2.6, 0.92)] {
                let xf = Transform2D { sx: s, sy: s, tx: 3.3, ty: 7.7 };
                let draw = |p: &Painter| {
                    p.clear(Color::from_hex(0xFFFFFF));
                    p.renderer.strokes_this_frame.set(DENSE_STROKES);
                    p.fill_geometry(&fill, xf, Color::from_hex_alpha(0x102030, a));
                    p.stroke_geometry(&path, xf, 3.0 * s, Color::from_hex_alpha(0x102030, a));
                };
                r.dense.set(false);
                let direct = frame(&r, draw);
                assert!(r.dense.get());
                assert!(direct.iter().any(|&v| v < 200));
                let _ = frame(&r, draw);
                let _ = frame(&r, draw);
                let ready = r.realizations.borrow().values().filter(|e| e.ready.is_some()).count();
                assert!(ready >= 2);
                let got = frame(&r, draw);
                let ink = |px: &[u8]| px.iter().map(|&v| 255 - v as u64).sum::<u64>() as f64;
                let ratio = ink(&got) / ink(&direct);
                println!("warp={warp} escala={s} alfa={a}: {:?} tinta={ratio:.3}", diff(&direct, &got));
                // Muy alejado, un trazo de ~1 px sale apenas más oscuro; a tamaño de lectura es igual
                let limit = if s < 0.5 { 0.35 } else { 0.05 };
                assert!((ratio - 1.0).abs() < limit, "escala {s}: tinta {ratio}");
            }
        }
    }

    #[test]
    fn static_layer_matches_direct_and_is_reused() {
        let r = renderer(true);
        let scene = |p: &Painter| {
            p.clear(Color::from_hex(0xF0F0F0));
            p.push_clip(Rect { x: 10.0, y: 10.0, w: 700.0, h: 500.0 });
            p.draw_polyline_round(&wave(5), 2.0, Color::from_hex(0x3040A0));
            p.draw_text("Hola", Rect { x: 50.0, y: 300.0, w: 90.0, h: 30.0 }, 14.0, true, TextAlign::Center, Color::from_hex(0));
            p.pop_clip();
        };
        let direct = frame(&r, scene);
        let calls = Cell::new(0);
        for key in [1u64, 1, 1, 2] {
            let got = frame(&r, |p| {
                assert!(p.draw_static_layer(&[key], |p| {
                    calls.set(calls.get() + 1);
                    scene(p);
                }));
            });
            assert_eq!(diff(&direct, &got).0, 0);
        }
        assert_eq!(calls.get(), 2);
        // En uso: el reposo no la suelta. Un cuadro sin capa: sí.
        r.trim_idle();
        assert!(r.static_layer.borrow().is_some());
        frame(&r, scene);
        r.trim_idle();
        assert!(r.static_layer.borrow().is_none());
    }

    #[test]
    fn sparse_views_do_not_keep_realizations() {
        let r = renderer(true);
        let xf = Transform2D { sx: 1.0, sy: 1.0, tx: 0.0, ty: 0.0 };
        let strokes = |n: usize| {
            frame(&r, |p| {
                let g = p.build_fill_geometry(&[ribbon(1)]).unwrap();
                (0..n).for_each(|_| p.fill_geometry(&g, xf, Color::from_hex(0)));
            });
        };
        strokes(100);
        strokes(100);
        assert!(r.realizations.borrow().is_empty());
        strokes(200);
        strokes(200);
        assert!(!r.realizations.borrow().is_empty());
        strokes(10);
        assert!(r.realizations.borrow().is_empty());
    }

    #[test]
    fn icon_bitmap_matches_direct_svg() {
        let r = renderer(true);
        let rect = Rect { x: 40.0, y: 50.0, w: 24.0, h: 24.0 };
        let c = Color::from_hex_alpha(0xCC3311, 0.6);
        let direct = frame(&r, |p| {
            p.clear(Color::from_hex(0xFFFFFF));
            assert!(p.draw_svg_direct(SVG, 24.0, rect, c));
        });
        for _ in 0..2 {
            let got = frame(&r, |p| {
                p.clear(Color::from_hex(0xFFFFFF));
                assert!(p.draw_icon_bitmap(SVG, 24.0, rect, c));
            });
            assert!(diff(&direct, &got).0 <= 2);
        }
        assert_eq!(r.icon_cache.borrow().len(), 1);
    }

    #[test]
    fn images_are_decoded_at_display_size_and_never_mixed_up() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        let solid = |b: u8, g: u8, rr: u8| {
            let bgra: Vec<u8> = std::iter::repeat_n([b, g, rr, 255], 800 * 600).flatten().collect();
            Arc::new(crate::image::encode_bgra_to_png(800, 600, &bgra).unwrap())
        };
        let r = renderer(true);
        let show = |img: &Arc<Vec<u8>>, w: f32| {
            let px = frame(&r, |p| {
                p.clear(Color::from_hex(0xFFFFFF));
                assert!(p.draw_png(img, Rect { x: 0.0, y: 0.0, w, h: w * 0.75 }));
            });
            let at = (10 * W as usize + 10) * 4;
            [px[at], px[at + 1], px[at + 2]]
        };
        let cached = || {
            let c = r.image_cache.borrow();
            c.iter().map(|e| unsafe { e.bitmap.GetPixelSize() }.width).collect::<Vec<_>>()
        };
        let red = solid(0, 0, 255);
        assert_eq!(show(&red, 100.0), [0, 0, 255]);
        assert_eq!(cached(), [100]);
        assert_eq!(show(&red, 400.0), [0, 0, 255]);
        assert_eq!(cached(), [400]);
        // Más chica: alcanza con la que ya está
        show(&red, 90.0);
        assert_eq!(cached(), [400]);
        // Otra imagen, aunque el sistema le dé la memoria de la anterior, no hereda su textura
        drop(red);
        for (b, g, rr) in [(255, 0, 0), (0, 255, 0), (255, 255, 0)] {
            assert_eq!(show(&solid(b, g, rr), 200.0), [b, g, rr]);
            assert_eq!(cached().len(), 1);
        }
    }

    #[test]
    fn opacity_group_does_not_darken_overlaps() {
        let r = renderer(true);
        let px = frame(&r, |p| {
            p.clear(Color::from_hex(0xFFFFFF));
            p.with_opacity(Rect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 }, 0.5, || {
                p.fill_rect(Rect { x: 10.0, y: 10.0, w: 60.0, h: 60.0 }, Color::from_hex(0));
                p.fill_rect(Rect { x: 40.0, y: 10.0, w: 60.0, h: 60.0 }, Color::from_hex(0));
            });
        });
        let at = |x: usize| px[(30 * W as usize + x) * 4];
        assert_eq!(at(20), at(50));
        assert!((at(20) as i32 - 128).abs() <= 1);
    }

    /// Medición manual: `cargo test --release -p platform -- --ignored --nocapture bench`
    #[test]
    #[ignore]
    fn bench_static_layer_and_realizations() {
        for warp in [false, true] {
            let r = renderer(warp);
            let mut geoms = Vec::new();
            r.render(96.0, W as f32, H as f32, |p| {
                geoms = (0..800).filter_map(|k| p.build_fill_geometry(&[ribbon(k)])).collect();
            });
            let xf = Transform2D { sx: 1.5, sy: 1.5, tx: 0.0, ty: 0.0 };
            let scene = |p: &Painter| {
                p.clear(Color::from_hex(0xFFFFFF));
                for g in &geoms {
                    p.fill_geometry(g, xf, Color::from_hex(0x102030));
                }
            };
            let time = |label: &str, f: &mut dyn FnMut(&Painter)| {
                let mut ms = Vec::new();
                for _ in 0..30 {
                    let t = std::time::Instant::now();
                    r.render(96.0, W as f32, H as f32, |p| f(p));
                    ms.push(t.elapsed().as_secs_f64() * 1000.0);
                    read(&r); // espera a la GPU entre cuadros
                }
                ms.sort_by(f64::total_cmp);
                println!("warp={warp} {label}: {:.2} ms de CPU por cuadro (mediana)", ms[15]);
            };
            time("directo", &mut |p| {
                p.renderer.realizations.borrow_mut().clear();
                scene(p)
            });
            time("teselado guardado", &mut |p| scene(p));
            time("capa estática", &mut |p| {
                p.draw_static_layer(&[1], scene);
            });
        }
    }
}
