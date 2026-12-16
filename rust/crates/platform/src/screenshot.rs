use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use anyhow::Context;

/// Encodes straight-alpha 8-bit RGBA pixels to a PNG file.
pub fn write_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(
        width > 0 && height > 0,
        "cannot write zero-sized PNG ({width}x{height})"
    );
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .context("PNG buffer size overflow")?;
    anyhow::ensure!(
        rgba.len() >= expected,
        "RGBA buffer too small: got {}, expected {}",
        rgba.len(),
        expected
    );

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header()?;
    png_writer.write_image_data(&rgba[..expected])?;
    png_writer.finish()?;
    Ok(())
}

/// Composites a premultiplied-alpha RGBA image onto a solid RGB backdrop with optional padding,
/// returning straight-alpha opaque RGBA pixels ideal for taskbar/menu-bar preview PNGs.
pub fn composite_premultiplied_rgba_on_backdrop(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    pad_x: u32,
    pad_y: u32,
    bg_rgb: (u8, u8, u8),
) -> (u32, u32, Vec<u8>) {
    let out_w = src_w + pad_x * 2;
    let out_h = src_h + pad_y * 2;
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];

    for px in out.chunks_exact_mut(4) {
        px[0] = bg_rgb.0;
        px[1] = bg_rgb.1;
        px[2] = bg_rgb.2;
        px[3] = 255;
    }

    for y in 0..src_h {
        for x in 0..src_w {
            let s_idx = ((y as usize) * (src_w as usize) + (x as usize)) * 4;
            let d_idx = (((y + pad_y) as usize) * (out_w as usize) + ((x + pad_x) as usize)) * 4;
            if s_idx + 3 >= src_rgba.len() || d_idx + 3 >= out.len() {
                continue;
            }
            let sr = src_rgba[s_idx] as f32;
            let sg = src_rgba[s_idx + 1] as f32;
            let sb = src_rgba[s_idx + 2] as f32;
            let sa = src_rgba[s_idx + 3] as f32 / 255.0;
            let inv = 1.0 - sa;
            out[d_idx] = (sr + bg_rgb.0 as f32 * inv).round().clamp(0.0, 255.0) as u8;
            out[d_idx + 1] = (sg + bg_rgb.1 as f32 * inv).round().clamp(0.0, 255.0) as u8;
            out[d_idx + 2] = (sb + bg_rgb.2 as f32 * inv).round().clamp(0.0, 255.0) as u8;
            out[d_idx + 3] = 255;
        }
    }

    (out_w, out_h, out)
}

/// Converts premultiplied BGRA (Win32 Direct2D / GDI DIB) to premultiplied RGBA.
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = vec![0u8; bgra.len()];
    for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    rgba
}

/// Converts BGRA with opaque or straight alpha to opaque RGBA (alpha forced to 255 when all alpha==0).
pub fn bgra_window_pixels_to_rgba(bgra: &[u8], force_opaque_if_zero_alpha: bool) -> Vec<u8> {
    let all_zero_alpha = force_opaque_if_zero_alpha
        && bgra.chunks_exact(4).all(|px| px[3] == 0);
    let mut rgba = vec![0u8; bgra.len()];
    for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = if all_zero_alpha { 255 } else { src[3] };
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_valid_png_with_expected_signature_and_dimensions() {
        let tmp = std::env::temp_dir().join(format!(
            "aum-png-test-{}.png",
            std::process::id()
        ));
        let pixels = vec![0x4F, 0x8C, 0xFF, 0xFF].repeat(4 * 3);
        write_rgba_png(&tmp, 4, 3, &pixels).expect("write png");

        let bytes = fs::read(&tmp).expect("read png");
        let _ = fs::remove_file(&tmp);
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        assert_eq!((w, h), (4, 3));
    }
}
