use windows::Win32::{
    Graphics::{
        Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext},
        Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
            GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
            WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
            WICDecodeMetadataCacheOnDemand,
        },
    },
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET},
    UI::Shell::SHCreateMemStream,
};

/// Lee `(ancho, alto)` desde el encabezado PNG (`IHDR`) sin decodificar píxeles.
pub fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if png.len() < 24 || png[..8] != SIG || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (w > 0 && h > 0).then_some((w, h))
}

fn wic_factory() -> Option<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() }
}

/// Decodifica bytes PNG a píxeles top-down 32bpp BGRA (`width * height * 4`).
pub fn decode_png_bgra(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if png.is_empty() {
        return None;
    }
    unsafe {
        let wic = wic_factory()?;
        let stream = SHCreateMemStream(Some(png))?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w > 16_384 || h > 16_384 {
            return None;
        }
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let stride = w.checked_mul(4)?;
        let len = (stride as usize).checked_mul(h as usize)?;
        let mut buf = vec![0u8; len];
        converter.CopyPixels(std::ptr::null(), stride, &mut buf).ok()?;
        Some((w, h, buf))
    }
}

/// Decodifica bytes PNG a RGB24 sobre fondo blanco (para embeber en exportación a PDF).
pub fn decode_png_rgb(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, bgra) = decode_png_bgra(png)?;
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in bgra.chunks_exact(4) {
        let (b, g, r, a) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
        let inv = 255 - a;
        rgb.push(((r * a + 255 * inv) / 255) as u8);
        rgb.push(((g * a + 255 * inv) / 255) as u8);
        rgb.push(((b * a + 255 * inv) / 255) as u8);
    }
    Some((w, h, rgb))
}

/// Codifica píxeles top-down 32bpp BGRA (`width * height * 4`) a PNG usando WIC nativo.
pub fn encode_bgra_to_png(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    let stride = width.checked_mul(4)?;
    let expected = (stride as usize).checked_mul(height as usize)?;
    if width == 0 || height == 0 || bgra.len() < expected {
        return None;
    }
    unsafe {
        let wic = wic_factory()?;
        let stream = SHCreateMemStream(None)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).ok()?;
        let frame = frame?;
        frame.Initialize(None).ok()?;
        frame.SetSize(width, height).ok()?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt).ok()?;
        frame.WritePixels(height, stride, &bgra[..expected]).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;

        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let size = usize::try_from(stat.cbSize).ok()?;
        if size == 0 {
            return None;
        }
        let mut pos = 0u64;
        stream.Seek(0, STREAM_SEEK_SET, Some(&mut pos)).ok()?;
        let mut out = vec![0u8; size];
        let mut read = 0u32;
        stream
            .Read(out.as_mut_ptr() as *mut _, size as u32, Some(&mut read))
            .ok()
            .ok()?;
        out.truncate(read as usize);
        Some(out)
    }
}

/// Decodifica PNG directamente a un `ID2D1Bitmap1` en GPU (usado por la caché de imágenes).
/// `level` divide cada lado por `2^level` al decodificar: una foto grande mostrada chica no ocupa
/// memoria de más (y se ve mejor que achicándola al dibujar).
pub(crate) fn load_png_bitmap(context: &ID2D1DeviceContext, png: &[u8], level: u32) -> Option<ID2D1Bitmap1> {
    if png.is_empty() {
        return None;
    }
    unsafe {
        let wic = wic_factory()?;
        let stream = SHCreateMemStream(Some(png))?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        if level == 0 {
            return context.CreateBitmapFromWicBitmap(&converter, None).ok();
        }
        let (mut w, mut h) = (0u32, 0u32);
        converter.GetSize(&mut w, &mut h).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&converter, (w >> level).max(1), (h >> level).max(1), WICBitmapInterpolationModeFant)
            .ok()?;
        context.CreateBitmapFromWicBitmap(&scaler, None).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_roundtrip_dimensions_and_pixels() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        // 2x2 BGRA: rojo, verde, azul, blanco
        let bgra = vec![
            0, 0, 255, 255, 0, 255, 0, 255,
            255, 0, 0, 255, 255, 255, 255, 255,
        ];
        let png = encode_bgra_to_png(2, 2, &bgra).expect("PNG encode");
        assert_eq!(png_dimensions(&png), Some((2, 2)));
        let (w, h, rgb) = decode_png_rgb(&png).expect("PNG decode");
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgb[0..3], &[255, 0, 0]);
        assert_eq!(&rgb[3..6], &[0, 255, 0]);
        assert_eq!(&rgb[6..9], &[0, 0, 255]);
        assert_eq!(&rgb[9..12], &[255, 255, 255]);
    }
}
