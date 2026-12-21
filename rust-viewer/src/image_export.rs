//! Independent PNG export encoding. No canvas resize or readback on a normal
//! frame; the caller explicitly provides one resolved offscreen snapshot.
const ROW_ALIGN: u64 = 256;
const MAX_EXTRA_BYTES: u64 = 224 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub row: usize,
    pub padded: usize,
    pub required: usize,
    pub rgba: usize,
    pub estimated_extra: u64,
}

impl Layout {
    pub fn new(
        width: u32,
        height: u32,
        samples: u32,
        max_dimension: u32,
        max_mapped_bytes: u64,
    ) -> Result<Self, &'static str> {
        if width == 0 || height == 0 || width > max_dimension || height > max_dimension {
            return Err("Export dimensions exceed the device limit.");
        }
        if !matches!(samples, 1 | 4) {
            return Err("Unsupported export sample count.");
        }
        let row = u64::from(width) * 4;
        let stride = row.div_ceil(ROW_ALIGN) * ROW_ALIGN;
        let h = u64::from(height);
        let padded = stride.checked_mul(h).ok_or("Export size overflow.")?;
        let rgba = row.checked_mul(h).ok_or("Export size overflow.")?;
        let required = padded - (stride - row);
        if padded > max_mapped_bytes || stride > u64::from(u32::MAX) {
            return Err("Export readback exceeds the device buffer limit.");
        }
        // Additional simultaneous allocations, not a claim about device VRAM:
        // resolve + depth + optional MSAA color, full mapped buffer, and room
        // for tight CPU RGBA, PNG encoding and encoded output. Excludes existing
        // scene/viewport memory; callers must leave normal rendering intact.
        let target_planes =
            1 + u64::from(samples) + if samples > 1 { u64::from(samples) } else { 0 };
        let estimated_extra = rgba
            .checked_mul(target_planes + 3)
            .and_then(|x| x.checked_add(padded))
            .ok_or("Export size overflow.")?;
        if estimated_extra > MAX_EXTRA_BYTES {
            return Err("Export exceeds its allocation budget at this sample count.");
        }
        Ok(Self {
            width,
            height,
            stride: stride as u32,
            row: row as usize,
            padded: padded as usize,
            required: required as usize,
            rgba: rgba as usize,
            estimated_extra,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channels {
    Rgba,
    Bgra,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attachment {
    /// Linear arithmetic on attachment bytes, as with an unorm display
    /// target. Keep opaque bytes identical to the ordinary viewport.
    Unorm,
    /// sRGB storage of colors blended in linear light; alpha is never gamma encoded.
    Srgb,
}

fn decode_srgb(s: f64) -> f64 {
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}
fn encode_srgb(l: f64) -> f64 {
    if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_unpremultiply_table() -> Vec<u8> {
    let linear: [f64; 256] = std::array::from_fn(|i| decode_srgb(i as f64 / 255.0));
    let mut colors = vec![0; 256 * 256];
    for a in 1..255 {
        for (c, l) in linear.iter().enumerate() {
            colors[a * 256 + c] =
                (encode_srgb((l * 255.0 / a as f64).min(1.0)) * 255.0).round() as u8;
        }
    }
    colors
}

fn normalize(
    layout: Layout,
    readback: &[u8],
    order: Channels,
    attachment: Attachment,
) -> Result<Vec<u8>, &'static str> {
    if readback.len() != layout.padded && readback.len() != layout.required {
        return Err("Mismatched export buffer span.");
    }
    let mut out = vec![0; layout.rgba];
    let mut srgb_table = None;
    let stride = layout.stride as usize;
    for (y, dst) in out.chunks_exact_mut(layout.row).enumerate() {
        let src = &readback[y * stride..y * stride + layout.row];
        dst.copy_from_slice(src);
        for p in dst.chunks_exact_mut(4) {
            if order == Channels::Bgra {
                p.swap(0, 2);
            }
            let a = p[3];
            match a {
                0 => p[..3].fill(0),
                255 => (),
                a if attachment == Attachment::Unorm => {
                    for c in &mut p[..3] {
                        *c = ((u32::from(*c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255)
                            as u8;
                    }
                }
                a => {
                    let table = srgb_table.get_or_insert_with(srgb_unpremultiply_table);
                    for c in &mut p[..3] {
                        *c = table[usize::from(a) * 256 + usize::from(*c)];
                    }
                }
            }
        }
    }
    Ok(out)
}

fn encode(
    layout: Layout,
    bytes: &[u8],
    order: Channels,
    attachment: Attachment,
) -> Result<Vec<u8>, &'static str> {
    let pixels = normalize(layout, bytes, order, attachment)?;
    let mut result = Vec::new();
    let mut enc = png::Encoder::new(&mut result, layout.width, layout.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = enc
        .write_header()
        .map_err(|_| "Cannot start encoding PNG.")?;
    writer
        .write_image_data(&pixels)
        .map_err(|_| "Cannot encode image pixels.")?;
    writer.finish().map_err(|_| "Cannot finish PNG.")?;
    Ok(result)
}

#[cfg(all(target_arch = "wasm32", feature = "wasm-image"))]
use wasm_bindgen::prelude::*;

#[cfg(all(target_arch = "wasm32", feature = "wasm-image"))]
#[wasm_bindgen]
pub fn encode_png(
    width: u32,
    height: u32,
    samples: u32,
    bgra: bool,
    srgb_attachment: bool,
    pixels: &[u8],
) -> Result<Box<[u8]>, JsValue> {
    let to_js = |e| JsValue::from_str(e);
    let layout = Layout::new(width, height, samples, 8192, MAX_EXTRA_BYTES).map_err(to_js)?;
    encode(
        layout,
        pixels,
        if bgra { Channels::Bgra } else { Channels::Rgba },
        if srgb_attachment {
            Attachment::Srgb
        } else {
            Attachment::Unorm
        },
    )
    .map(Vec::into_boxed_slice)
    .map_err(to_js)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn decode(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut png = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        let mut out = vec![0; png.output_buffer_size().unwrap()];
        let frame = png.next_frame(&mut out).unwrap();
        assert_eq!(frame.color_type, png::ColorType::Rgba);
        out.truncate(frame.buffer_size());
        (frame.width, frame.height, out)
    }

    #[test]
    fn odd_width_decoded_png_preserves_rows_padding_order_and_alpha() {
        let p = Layout::new(1001, 563, 1, 8192, u64::MAX).unwrap();
        assert_eq!(
            (p.row, p.stride, p.required, p.padded),
            (4004, 4096, 2305956, 2306048)
        );
        let mut raw = vec![0; p.required]; // final row's padding need not be present
        raw[0..4].copy_from_slice(&[0, 0, 128, 128]); // premultiplied half red in BGRA
        raw[4..8].copy_from_slice(&[123, 22, 56, 0]); // transparent stray color must disappear
        raw[4000..4004].copy_from_slice(&[210, 11, 155, 255]);
        raw[4004..4096].fill(0xAA);
        raw[4096..4100].copy_from_slice(&[33, 12, 25, 255]);
        raw[p.required - 4..].copy_from_slice(&[9, 8, 7, 255]);
        let (w, h, data) = decode(&encode(p, &raw, Channels::Bgra, Attachment::Unorm).unwrap());
        assert_eq!((w, h), (1001, 563));
        assert_eq!(&data[..8], &[255, 0, 0, 128, 0, 0, 0, 0]);
        assert_eq!(&data[4000..4008], &[155, 11, 210, 255, 25, 12, 33, 255]);
        assert_eq!(&data[data.len() - 4..], &[7, 8, 9, 255]);
        assert!(encode(p, &raw[..raw.len() - 1], Channels::Bgra, Attachment::Unorm).is_err());
    }

    #[test]
    fn srgb_shell_composites_over_dark_and_light_without_dark_halo() {
        let p = Layout::new(1, 1, 4, 8192, 256).unwrap();
        // Around linear [0.4,0.1,0] after accumulating straight [0.8,0.2,0] at half alpha.
        let stored = [170, 89, 0, 128];
        let (_, _, pixel) = decode(&encode(p, &stored, Channels::Rgba, Attachment::Srgb).unwrap());
        assert_eq!(pixel[3], 128);
        let alpha = f64::from(pixel[3]) / 255.;
        for (bg, expected) in [(0.0, [0.4, 0.1, 0.]), (1.0, [0.9, 0.6, 0.5])] {
            for c in 0..3 {
                let actual = decode_srgb(f64::from(pixel[c]) / 255.) * alpha + bg * (1. - alpha);
                assert!((actual - expected[c]).abs() < 0.009, "{bg} {c}: {actual}");
            }
        }
    }

    #[test]
    fn allocation_budget_counts_msaa_depth_cpu_and_padded_readback() {
        assert!(Layout::new(3840, 2160, 1, 8192, 134217728).is_ok());
        assert!(Layout::new(3840, 2160, 4, 8192, 134217728).is_err());
        assert!(Layout::new(1920, 1080, 4, 8192, 134217728).is_ok());
        assert!(Layout::new(1920, 1080, 2, 8192, 134217728).is_err());
        assert!(Layout::new(0, 1, 1, 8192, 134217728).is_err());
        assert!(Layout::new(8193, 1, 1, 8192, 134217728).is_err());
        assert!(Layout::new(1001, 563, 1, 8192, 2_306_047).is_err());
        assert!(Layout::new(u32::MAX, u32::MAX, 4, u32::MAX, u64::MAX).is_err());
    }
}
