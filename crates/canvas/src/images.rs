use std::sync::Arc;

use graphite_core::ImageData;
use platform::{Painter, Rect};

use crate::geometry::{Xform, point_in_polygon, rotate_point, rotated_rect_bounds};

const MIN_IMAGE_DIM: f32 = 20.0;

/// Imagen pegada en un cuaderno (en coordenadas de página; escala con zoom y scroll).
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasImage {
    pub uid: u64,
    pub page_index: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub png_bytes: Arc<Vec<u8>>,
    /// Rotación en radianes alrededor del centro de la imagen.
    pub rotation: f32,
    pub created_rev: u64,
    pub deleted_rev: Option<u64>,
}

impl CanvasImage {
    pub fn from_data(d: ImageData) -> Self {
        Self {
            uid: d.uid,
            page_index: d.page_index,
            x: d.x,
            y: d.y,
            w: d.w,
            h: d.h,
            png_bytes: d.png_bytes,
            rotation: d.rotation,
            created_rev: d.created_rev,
            deleted_rev: d.deleted_rev,
        }
    }

    pub fn to_data(&self) -> ImageData {
        ImageData {
            uid: self.uid,
            page_index: self.page_index,
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            png_bytes: Arc::clone(&self.png_bytes),
            rotation: self.rotation,
            created_rev: self.created_rev,
            deleted_rev: self.deleted_rev,
        }
    }

    pub fn is_visible(&self, rev: u64) -> bool {
        self.created_rev <= rev && self.deleted_rev.is_none_or(|d| d > rev)
    }

    pub fn raw_bounds(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    pub fn bounds(&self) -> Rect {
        rotated_rect_bounds(self.raw_bounds(), self.rotation)
    }

    fn apply_xform(&mut self, xf: &Xform) {
        let (x0, y0) = xf.apply(self.x, self.y);
        let (x1, y1) = xf.apply(self.x + self.w, self.y + self.h);
        self.x = x0.min(x1);
        self.y = y0.min(y1);
        self.w = (x1 - x0).abs().max(MIN_IMAGE_DIM);
        self.h = (y1 - y0).abs().max(MIN_IMAGE_DIM);
    }

    fn apply_rotation(&mut self, cx: f32, cy: f32, angle: f32) {
        let mx = self.x + self.w * 0.5;
        let my = self.y + self.h * 0.5;
        let (nx, ny) = rotate_point(mx, my, cx, cy, angle);
        self.x += nx - mx;
        self.y += ny - my;
        self.rotation = (self.rotation + angle).rem_euclid(std::f32::consts::TAU);
    }
}

/// Capa de imágenes pegadas con historial por revisiones (deshacer/rehacer y copia-en-escritura).
#[derive(Debug, Default)]
pub struct ImageLayer {
    pub images: Vec<CanvasImage>,
}

impl ImageLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_data(items: Vec<ImageData>) -> Self {
        Self {
            images: items.into_iter().map(CanvasImage::from_data).collect(),
        }
    }

    pub fn get(&self, uid: u64) -> Option<&CanvasImage> {
        self.images.iter().find(|im| im.uid == uid)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_image(
        &mut self,
        page_index: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        png_bytes: Arc<Vec<u8>>,
        rev: u64,
        uid: u64,
    ) {
        self.images.push(CanvasImage {
            uid,
            page_index,
            x,
            y,
            w: w.max(MIN_IMAGE_DIM),
            h: h.max(MIN_IMAGE_DIM),
            png_bytes,
            rotation: 0.0,
            created_rev: rev,
            deleted_rev: None,
        });
    }

    /// Imagen visible más reciente bajo `(x, y)`.
    pub fn hit_test(&self, page_index: u32, x: f32, y: f32, rev: u64) -> Option<u64> {
        self.images
            .iter()
            .rev()
            .find(|im| {
                if im.page_index != page_index || !im.is_visible(rev) {
                    return false;
                }
                let rb = im.raw_bounds();
                let (lx, ly) = rotate_point(x, y, rb.x + rb.w * 0.5, rb.y + rb.h * 0.5, -im.rotation);
                rb.contains(lx, ly)
            })
            .map(|im| im.uid)
    }

    pub fn bounds_of(&self, uids: &[u64]) -> Option<Rect> {
        self.images
            .iter()
            .filter(|im| uids.contains(&im.uid))
            .map(CanvasImage::bounds)
            .reduce(|a, b| a.union(&b))
    }

    pub fn select_in_polygon(&self, page_index: u32, polygon: &[(f32, f32)], rev: u64) -> Vec<u64> {
        let Some(poly_bounds) = Rect::from_points(polygon.iter().copied()) else {
            return Vec::new();
        };
        self.images
            .iter()
            .filter(|im| im.page_index == page_index && im.is_visible(rev))
            .filter(|im| {
                let b = im.bounds();
                if !b.intersects(&poly_bounds) {
                    return false;
                }
                let cx = b.x + b.w * 0.5;
                let cy = b.y + b.h * 0.5;
                point_in_polygon(cx, cy, polygon)
            })
            .map(|im| im.uid)
            .collect()
    }

    fn copy_on_write(&mut self, uid: u64, rev: u64, next_uid: &mut u64) -> Option<usize> {
        let i = self.images.iter().position(|im| im.uid == uid && im.is_visible(rev))?;
        if self.images[i].created_rev == rev {
            return Some(i);
        }
        self.images[i].deleted_rev = Some(rev);
        let mut copy = self.images[i].clone();
        copy.uid = *next_uid;
        *next_uid += 1;
        copy.created_rev = rev;
        copy.deleted_rev = None;
        self.images.push(copy);
        Some(self.images.len() - 1)
    }

    pub fn transform(&mut self, uids: &[u64], xf: &Xform, rev: u64, next_uid: &mut u64) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                self.images[i].apply_xform(xf);
                out.push(self.images[i].uid);
            }
        }
        out
    }

    pub fn rotate(
        &mut self,
        uids: &[u64],
        cx: f32,
        cy: f32,
        angle: f32,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for &uid in uids {
            if let Some(i) = self.copy_on_write(uid, rev, next_uid) {
                self.images[i].apply_rotation(cx, cy, angle);
                out.push(self.images[i].uid);
            }
        }
        out
    }

    pub fn delete(&mut self, uids: &[u64], rev: u64) -> bool {
        let mut any = false;
        self.images.retain_mut(|im| {
            if !uids.contains(&im.uid) || !im.is_visible(rev) {
                return true;
            }
            any = true;
            if im.created_rev == rev {
                return false;
            }
            im.deleted_rev = Some(rev);
            true
        });
        any
    }

    pub fn insert_copies(
        &mut self,
        sources: &[CanvasImage],
        page_index: u32,
        xf: &Xform,
        rev: u64,
        next_uid: &mut u64,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for src in sources {
            let mut copy = src.clone();
            copy.apply_xform(xf);
            copy.uid = *next_uid;
            *next_uid += 1;
            copy.page_index = page_index;
            copy.created_rev = rev;
            copy.deleted_rev = None;
            out.push(copy.uid);
            self.images.push(copy);
        }
        out
    }

    pub fn duplicate_page(&mut self, from_page: u32, to_page: u32, rev: u64, next_uid: &mut u64) {
        let sources: Vec<CanvasImage> = self
            .images
            .iter()
            .filter(|im| im.page_index == from_page && im.is_visible(rev))
            .cloned()
            .collect();
        self.insert_copies(&sources, to_page, &Xform::identity(), rev, next_uid);
    }

    pub fn truncate_after(&mut self, rev: u64) {
        self.images.retain(|im| im.created_rev <= rev);
        for im in &mut self.images {
            if im.deleted_rev.is_some_and(|d| d > rev) {
                im.deleted_rev = None;
            }
        }
    }

    pub fn compact_before(&mut self, min_rev: u64) {
        self.images.retain(|im| im.deleted_rev.is_none_or(|d| d > min_rev));
    }

    /// `view` es el área visible: lo que queda afuera ni se decodifica.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_page(
        &self,
        painter: &Painter,
        page_index: u32,
        page_rect: Rect,
        src_w: f32,
        src_h: f32,
        rev: u64,
        view: Rect,
    ) {
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        let sx = page_rect.w / src_w;
        let sy = page_rect.h / src_h;
        for im in &self.images {
            if im.page_index != page_index || !im.is_visible(rev) {
                continue;
            }
            let dest = Rect {
                x: page_rect.x + im.x * sx,
                y: page_rect.y + im.y * sy,
                w: im.w * sx,
                h: im.h * sy,
            };
            if !rotated_rect_bounds(dest, im.rotation).intersects(&view) {
                continue;
            }
            painter.with_rotation(dest.x + dest.w * 0.5, dest.y + dest.h * 0.5, im.rotation, || {
                painter.draw_png(&im.png_bytes, dest);
            });
        }
    }
}
