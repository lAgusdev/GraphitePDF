use std::cell::RefCell;

use windows::{
    Foundation::Numerics::{Matrix3x2, Vector2},
    Win32::{
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_COLOR_F, D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
                D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINE_JOIN_ROUND,
                D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES1,
                D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
                ID2D1SolidColorBrush, ID2D1StrokeStyle,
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
        UI::WindowsAndMessaging::HICON,
    },
};

use crate::{
    pdf_native::NativePdf,
    text::{TextAlign, TextEngine},
};

/// Tope fijo de páginas PDF en caché de GPU (actual + anterior + siguiente: control estricto de RAM/VRAM).
const MAX_CACHED_PAGES: usize = 3;
/// Tope máximo de lado en píxeles por página cacheada para evitar explosión de memoria en zoom 300% + HiDPI.
const MAX_PAGE_DIM: f32 = 1800.0;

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
}

/// Color RGBA en rango 0.0..=1.0 (tipo seguro para el front).
#[derive(Debug, Clone, Copy)]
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
#[derive(Debug, Clone, Copy)]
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

    fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

/// "Mesa de dibujo" segura que recibe `on_paint`.
pub struct Painter<'a> {
    factory: &'a ID2D1Factory1,
    context: &'a ID2D1DeviceContext,
    pdf_context: &'a ID2D1DeviceContext,
    brush: &'a ID2D1SolidColorBrush,
    round_stroke: &'a ID2D1StrokeStyle,
    app_logo: Option<&'a ID2D1Bitmap1>,
    text: &'a TextEngine,
    pdf_renderer: &'a IPdfRendererNative,
    page_cache: &'a RefCell<Vec<CachedPage>>,
    dpi: f32,
    width: f32,
    height: f32,
}

impl<'a> Painter<'a> {
    /// Devuelve el tamaño actual de la ventana en píxeles lógicos (DIPs).
    pub fn size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    pub fn clear(&self, color: Color) {
        let c = color.to_d2d();
        unsafe {
            self.context.Clear(Some(&c));
        }
    }

    /// Dibuja el logo incrustado de la app (`icon.ico`) acelerado por GPU.
    pub fn draw_app_logo(&self, dest: Rect) -> bool {
        let Some(bmp) = self.app_logo else {
            return false;
        };
        let d = dest.to_d2d();
        unsafe {
            self.context.DrawBitmap(
                bmp,
                Some(&d),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
        true
    }

    pub fn fill_rect(&self, rect: Rect, color: Color) {
        let c = color.to_d2d();
        let r = rect.to_d2d();
        unsafe {
            self.brush.SetColor(&c);
            self.context.FillRectangle(&r, self.brush);
        }
    }

    pub fn fill_rounded_rect(&self, rect: Rect, radius: f32, color: Color) {
        let c = color.to_d2d();
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush.SetColor(&c);
            self.context.FillRoundedRectangle(&rr, self.brush);
        }
    }

    pub fn stroke_rounded_rect(&self, rect: Rect, radius: f32, color: Color, stroke_width: f32) {
        let c = color.to_d2d();
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush.SetColor(&c);
            self.context
                .DrawRoundedRectangle(&rr, self.brush, stroke_width, None);
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, radius: f32, color: Color) {
        let rect = Rect {
            x: cx - radius,
            y: cy - radius,
            w: radius * 2.0,
            h: radius * 2.0,
        };
        self.fill_rounded_rect(rect, radius, color);
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, radius: f32, color: Color, stroke_width: f32) {
        let rect = Rect {
            x: cx - radius,
            y: cy - radius,
            w: radius * 2.0,
            h: radius * 2.0,
        };
        self.stroke_rounded_rect(rect, radius, color, stroke_width);
    }

    /// Dibuja el contorno de un círculo/elipse inscrito en `rect`.
    pub fn stroke_ellipse(&self, rect: Rect, color: Color, stroke_width: f32) {
        let c = color.to_d2d();
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: rect.w * 0.5,
            radiusY: rect.h * 0.5,
        };
        unsafe {
            self.brush.SetColor(&c);
            self.context
                .DrawRoundedRectangle(&rr, self.brush, stroke_width, None);
        }
    }

    /// Dibuja un segmento de tinta con extremos redondeados (acelerado por GPU).
    pub fn draw_line_round(&self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Color) {
        let c = color.to_d2d();
        unsafe {
            self.brush.SetColor(&c);
            self.context.DrawLine(
                Vector2 { x: x1, y: y1 },
                Vector2 { x: x2, y: y2 },
                self.brush,
                width,
                self.round_stroke,
            );
        }
    }

    /// Dibuja una curva suave con interpolación cuadrática de Bézier (puntos medios) en 1 sola pasada GPU.
    /// Elimina los vértices poligonales sin guardar puntos extra en RAM y sin superponer transparencias.
    pub fn draw_smooth_curve(&self, points: &[(f32, f32)], width: f32, color: Color) {
        if points.len() < 2 {
            return;
        }
        if points.len() == 2 {
            self.draw_line_round(points[0].0, points[0].1, points[1].0, points[1].1, width, color);
            return;
        }

        let Ok(path) = (unsafe { self.factory.CreatePathGeometry() }) else {
            return;
        };
        let Ok(sink) = (unsafe { path.Open() }) else {
            return;
        };

        let start = Vector2 {
            x: points[0].0,
            y: points[0].1,
        };
        unsafe {
            sink.BeginFigure(start, D2D1_FIGURE_BEGIN_HOLLOW);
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
            let prev = points[points.len() - 2];
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: Vector2 { x: prev.0, y: prev.1 },
                point2: Vector2 { x: last.0, y: last.1 },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();

            let c = color.to_d2d();
            self.brush.SetColor(&c);
            self.context
                .DrawGeometry(&path, self.brush, width, self.round_stroke);
        }
    }

    /// Dibuja una polilínea completa en una sola pasada de Direct2D (`ID2D1PathGeometry`),
    /// evitando que trazos semitransparentes (como el resaltador) se superpongan en los vértices.
    pub fn draw_polyline_round(&self, points: &[(f32, f32)], width: f32, color: Color) {
        if points.len() < 2 {
            return;
        }
        let Ok(path) = (unsafe { self.factory.CreatePathGeometry() }) else {
            return;
        };
        let Ok(sink) = (unsafe { path.Open() }) else {
            return;
        };

        let start = Vector2 {
            x: points[0].0,
            y: points[0].1,
        };
        let rest: Vec<Vector2> = points[1..]
            .iter()
            .map(|&(x, y)| Vector2 { x, y })
            .collect();

        unsafe {
            sink.BeginFigure(start, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();

            let c = color.to_d2d();
            self.brush.SetColor(&c);
            self.context
                .DrawGeometry(&path, self.brush, width, self.round_stroke);
        }
    }

    pub fn draw_text(
        &self,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        align: TextAlign,
        color: Color,
    ) {
        let Ok(format) = self.text.create_format(size, bold, align) else {
            return;
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let d2d_rect = rect.to_d2d();
        let c = color.to_d2d();

        unsafe {
            self.brush.SetColor(&c);
            self.context.DrawText(
                &utf16,
                &format,
                &d2d_rect,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// Libera la caché de páginas PDF en GPU (útil al volver a Inicio o cambiar a cuadernos sin PDF).
    pub fn clear_pdf_cache(&self) {
        self.page_cache.borrow_mut().clear();
    }

    /// Renderiza una página PDF usando la caché LRU en GPU (`ID2D1Bitmap1`).
    /// Si ya está cacheada a esta resolución, copia el bitmap en <0.1ms sin llamar a `Windows.Data.Pdf`.
    pub fn draw_pdf_page(&self, pdf: &NativePdf, page_index: u32, dest: Rect) {
        let scale = self.dpi / 96.0;
        let raw_w = (dest.w * scale).max(1.0);
        let raw_h = (dest.h * scale).max(1.0);
        let cap_scale = (MAX_PAGE_DIM / raw_w.max(raw_h)).min(1.0);
        let width_px = (raw_w * cap_scale).round().max(1.0) as u32;
        let height_px = (raw_h * cap_scale).round().max(1.0) as u32;
        let key = PageCacheKey {
            doc_id: pdf.id(),
            page_index,
            width_px,
            height_px,
        };

        // 1. Buscar en la caché LRU en GPU
        let cached_bitmap = {
            let mut cache = self.page_cache.borrow_mut();
            if let Some(pos) = cache.iter().position(|e| e.key == key) {
                let entry = cache.remove(pos);
                let bmp = entry.bitmap.clone();
                cache.insert(0, entry);
                Some(bmp)
            } else {
                None
            }
        };

        let bitmap = if let Some(bmp) = cached_bitmap {
            bmp
        } else {
            // 2. Cache MISS: renderizamos una sola vez a un ID2D1Bitmap1 offscreen en GPU
            let Some(bmp) = self.rasterize_pdf_page(pdf, page_index, width_px, height_px) else {
                return;
            };
            let mut cache = self.page_cache.borrow_mut();
            if cache.len() >= MAX_CACHED_PAGES {
                cache.pop(); // Expulsa la página menos usada recientemente
            }
            cache.insert(
                0,
                CachedPage {
                    key,
                    bitmap: bmp.clone(),
                },
            );
            bmp
        };

        let dest_rect = dest.to_d2d();
        unsafe {
            self.context.DrawBitmap(
                &bitmap,
                Some(&dest_rect),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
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
            self.pdf_context.CreateBitmap(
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
            self.pdf_context.SetTarget(&bitmap);
            self.pdf_context.SetDpi(96.0, 96.0);
            self.pdf_context.SetTransform(&identity);
            self.pdf_context.BeginDraw();
            self.pdf_context.Clear(Some(&white));
            let _ = self.pdf_renderer.RenderPageToDeviceContext(
                &page,
                self.pdf_context,
                Some(&params),
            );
            let _ = self.pdf_context.EndDraw(None, None);
            self.pdf_context.SetTarget(None);
        }

        Some(bitmap)
    }
}

pub(crate) struct D2dRenderer {
    _factory: ID2D1Factory1,
    _device: ID2D1Device,
    context: ID2D1DeviceContext,
    pdf_context: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    app_logo: Option<ID2D1Bitmap1>,
    text: TextEngine,
    pdf_renderer: IPdfRendererNative,
    page_cache: RefCell<Vec<CachedPage>>,
}

impl D2dRenderer {
    pub fn new(
        dxgi_device: &IDXGIDevice,
        swap_chain: &IDXGISwapChain1,
        dpi: f32,
        icon: HICON,
    ) -> Result<Self, String> {
        let factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| format!("D2D1CreateFactory falló: {e}"))?;

        let device = unsafe { factory.CreateDevice(dxgi_device) }
            .map_err(|e| format!("CreateDevice D2D falló: {e}"))?;

        let context = unsafe { device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
            .map_err(|e| format!("CreateDeviceContext falló: {e}"))?;

        let pdf_context = unsafe { device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
            .map_err(|e| format!("CreateDeviceContext (PDF) falló: {e}"))?;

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
        let round_stroke: ID2D1StrokeStyle = unsafe { factory.CreateStrokeStyle(&stroke_props, None) }
            .map_err(|e| format!("CreateStrokeStyle falló: {e}"))?
            .into();

        let text = TextEngine::new()?;
        let pdf_renderer = unsafe { PdfCreateRenderer(dxgi_device) }
            .map_err(|e| format!("PdfCreateRenderer falló: {e}"))?;
        let app_logo = load_logo_bitmap(&context, icon);

        let renderer = Self {
            _factory: factory,
            _device: device,
            context,
            pdf_context,
            brush,
            round_stroke,
            app_logo,
            text,
            pdf_renderer,
            page_cache: RefCell::new(Vec::with_capacity(MAX_CACHED_PAGES)),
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

    pub fn render(&self, dpi: f32, logical_w: f32, logical_h: f32, draw: impl FnOnce(&mut Painter)) {
        unsafe {
            self.context.BeginDraw();
        }
        let mut painter = Painter {
            factory: &self._factory,
            context: &self.context,
            pdf_context: &self.pdf_context,
            brush: &self.brush,
            round_stroke: &self.round_stroke,
            app_logo: self.app_logo.as_ref(),
            text: &self.text,
            pdf_renderer: &self.pdf_renderer,
            page_cache: &self.page_cache,
            dpi,
            width: logical_w,
            height: logical_h,
        };
        draw(&mut painter);
        unsafe {
            let _ = self.context.EndDraw(None, None);
        }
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

