use std::path::Path;

use image::{ImageBuffer, Rgba};

use crate::binary::{f16_to_f32, BinaryReader};

#[derive(Debug)]
#[allow(dead_code)]
pub struct DecodedTexture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub format: i32,
    pub rgba: Vec<u8>,
}

pub type ResourceResolver<'a> = &'a dyn Fn(&str, u64, u64) -> Option<Vec<u8>>;

pub fn texture_format_name(fmt: i32) -> &'static str {
    match fmt {
        1 => "Alpha8",
        2 => "ARGB4444",
        3 => "RGB24",
        4 => "RGBA32",
        5 => "ARGB32",
        7 => "RGB565",
        9 => "R16",
        10 => "DXT1",
        12 => "DXT5",
        13 => "RGBA4444",
        14 => "BGRA32",
        15 => "RHalf",
        16 => "RGHalf",
        17 => "RGBAHalf",
        18 => "RFloat",
        19 => "RGFloat",
        20 => "RGBAFloat",
        25 => "BC7",
        26 => "BC4",
        27 => "BC5",
        62 => "RG16",
        63 => "R8",
        _ => "Unsupported",
    }
}

/// Parses a Unity Texture2D object (Unity 5.x through Unity 6).
/// Uses a version-aware binary reader with fallback sanity checks.
pub fn extract_texture2d(
    data: &[u8],
    big_endian: bool,
    unity_major: u32,
    unity_minor: u32,
    resolver: ResourceResolver<'_>,
) -> Result<DecodedTexture, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;

    // Pre-width fallback header:
    // - Unity 6000.x+: m_ForcedFallbackFormat (i32) removed; only m_DownscaleFallback (bool)
    //   + m_IsAlphaChannelOptional (bool) + align4 (4 bytes total).
    // - Unity 2020.2–2023.x: m_ForcedFallbackFormat (i32) + m_DownscaleFallback (bool)
    //   + m_IsAlphaChannelOptional (bool) + align4 (8 bytes total).
    // - Unity 2017.3–2020.1: m_ForcedFallbackFormat (i32) + m_DownscaleFallback (bool) + align4 (8 bytes total).
    if unity_major >= 6000 {
        r.skip(1)?; // m_DownscaleFallback
        r.skip(1)?; // m_IsAlphaChannelOptional
        r.align4()?;
    } else if unity_major > 2017 || (unity_major == 2017 && unity_minor >= 3) {
        r.skip(4)?; // m_ForcedFallbackFormat
        r.skip(1)?; // m_DownscaleFallback
        if unity_major > 2020 || (unity_major == 2020 && unity_minor >= 2) {
            r.skip(1)?; // m_IsAlphaChannelOptional
        }
        r.align4()?;
    }

    let width = r.read_i32()?;
    let height = r.read_i32()?;
    let _complete_image_size = r.read_i32()?;
    if unity_major >= 2020 {
        let _mips_stripped = r.read_i32()?;
    }
    let format = r.read_i32()?;
    let _mip_count = r.read_i32()?;
    let _is_readable = r.read_bool()?;
    if unity_major >= 2020 {
        let _is_preprocessed = r.read_bool()?;
    }
    if unity_major > 2019 || (unity_major == 2019 && unity_minor >= 3) {
        let _ignore_mipmap_limit = r.read_bool()?;
    }

    // Unity 2022.2+ (incl. 2022.3 LTS, 2023.x, Unity 6000.x):
    // align4 -> m_MipmapLimitGroupName (aligned string) -> m_StreamingMipmaps (bool) -> align4
    if unity_major > 2022 || (unity_major == 2022 && unity_minor >= 2) {
        r.align4()?;
        let _mipmap_limit_group = r.read_aligned_string()?;
        let _streaming_mipmaps = r.read_bool()?;
        r.align4()?;
    } else {
        if unity_major > 2018 || (unity_major == 2018 && unity_minor >= 2) {
            let _streaming_mipmaps = r.read_bool()?;
        }
        r.align4()?;
    }

    if unity_major > 2018 || (unity_major == 2018 && unity_minor >= 2) {
        let _streaming_mipmaps_priority = r.read_i32()?;
    }

    let _image_count = r.read_i32()?;
    let _texture_dimension = r.read_i32()?;

    // GLTextureSettings
    let _filter_mode = r.read_i32()?;
    let _aniso = r.read_i32()?;
    let _mip_bias = r.read_f32()?;
    if unity_major >= 2017 {
        let _wrap_u = r.read_i32()?;
        let _wrap_v = r.read_i32()?;
        let _wrap_w = r.read_i32()?;
    } else {
        let _wrap_mode = r.read_i32()?;
    }

    let _lightmap_format = r.read_i32()?;
    let _color_space = r.read_i32()?;

    // m_PlatformBlob (2020.2+)
    if unity_major > 2020 || (unity_major == 2020 && unity_minor >= 2) {
        let blob_len = r.read_i32()?;
        if blob_len > 0 && (blob_len as usize) <= r.remaining() {
            r.skip(blob_len as usize)?;
            r.align4()?;
        }
    }

    if width <= 0 || height <= 0 || width > 16384 || height > 16384 {
        return Err(format!(
            "Texture2D '{name}': invalid dimensions ({width}x{height})"
        ));
    }

    let image_data_size = r.read_i32()?;
    let mut image_bytes: Vec<u8> = if image_data_size > 0 && (image_data_size as usize) <= r.remaining() {
        let b = r.read_bytes(image_data_size as usize)?.to_vec();
        r.align4()?;
        b
    } else {
        if image_data_size > 0 {
            return Err(format!(
                "Texture2D '{name}': inline image size {image_data_size} exceeds remaining bytes"
            ));
        }
        r.align4()?;
        Vec::new()
    };

    // If inline image data is empty, try m_StreamData (StreamingInfo)
    if image_bytes.is_empty() && r.remaining() >= 12 {
        let offset = if unity_major >= 2020 {
            r.read_u64()?
        } else {
            r.read_u32()? as u64
        };
        let size = r.read_u32()? as u64;
        let path = r.read_aligned_string().unwrap_or_default();
        if size > 0 && !path.is_empty() {
            if let Some(streamed) = resolver(&path, offset, size) {
                image_bytes = streamed;
            } else {
                return Err(format!(
                    "Texture2D '{name}': missing streamed resource '{path}' (offset {offset}, size {size})"
                ));
            }
        }
    }

    if image_bytes.is_empty() {
        return Err(format!("Texture2D '{name}': no pixel data found"));
    }

    let w = width as u32;
    let h = height as u32;
    let mut rgba = decode_pixels(format, w, h, &image_bytes).ok_or_else(|| {
        format!(
            "Texture2D '{name}': unsupported pixel format {format} ({})",
            texture_format_name(format)
        )
    })?;

    // Unity stores Texture2D rows bottom-to-top; flip vertically for standard PNG.
    flip_vertical_rgba(&mut rgba, w as usize, h as usize);

    Ok(DecodedTexture {
        name,
        width: w,
        height: h,
        format,
        rgba,
    })
}

pub fn save_texture_png(tex: &DecodedTexture, path: &Path) -> Result<(), String> {
    let img: ImageBuffer<Rgba<u8>, _> =
        ImageBuffer::from_raw(tex.width, tex.height, tex.rgba.clone())
            .ok_or_else(|| "invalid RGBA buffer size".to_string())?;
    img.save(path)
        .map_err(|e| format!("failed to write PNG {}: {e}", path.display()))
}

fn flip_vertical_rgba(buf: &mut [u8], width: usize, height: usize) {
    let row_bytes = width * 4;
    if buf.len() < row_bytes * height || height <= 1 {
        return;
    }
    let mut top = 0;
    let mut bottom = height - 1;
    let mut tmp = vec![0u8; row_bytes];
    while top < bottom {
        let t_off = top * row_bytes;
        let b_off = bottom * row_bytes;
        tmp.copy_from_slice(&buf[t_off..t_off + row_bytes]);
        buf.copy_within(b_off..b_off + row_bytes, t_off);
        buf[b_off..b_off + row_bytes].copy_from_slice(&tmp);
        top += 1;
        bottom -= 1;
    }
}

fn decode_pixels(format: i32, width: u32, height: u32, data: &[u8]) -> Option<Vec<u8>> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    let mut out = vec![0u8; pixels * 4];

    match format {
        1 => {
            // Alpha8
            if data.len() < pixels {
                return None;
            }
            for i in 0..pixels {
                out[i * 4] = 255;
                out[i * 4 + 1] = 255;
                out[i * 4 + 2] = 255;
                out[i * 4 + 3] = data[i];
            }
        }
        2 => {
            // ARGB4444 (u16 LE: A R G B nibbles)
            if data.len() < pixels * 2 {
                return None;
            }
            for i in 0..pixels {
                let v = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
                let b = ((v & 0xF) * 17) as u8;
                let g = (((v >> 4) & 0xF) * 17) as u8;
                let r = (((v >> 8) & 0xF) * 17) as u8;
                let a = (((v >> 12) & 0xF) * 17) as u8;
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        3 => {
            // RGB24
            if data.len() < pixels * 3 {
                return None;
            }
            for i in 0..pixels {
                out[i * 4] = data[i * 3];
                out[i * 4 + 1] = data[i * 3 + 1];
                out[i * 4 + 2] = data[i * 3 + 2];
                out[i * 4 + 3] = 255;
            }
        }
        4 => {
            // RGBA32
            if data.len() < pixels * 4 {
                return None;
            }
            out.copy_from_slice(&data[..pixels * 4]);
        }
        5 => {
            // ARGB32
            if data.len() < pixels * 4 {
                return None;
            }
            for i in 0..pixels {
                let a = data[i * 4];
                let r = data[i * 4 + 1];
                let g = data[i * 4 + 2];
                let b = data[i * 4 + 3];
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        7 => {
            // RGB565
            if data.len() < pixels * 2 {
                return None;
            }
            for i in 0..pixels {
                let v = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
                let r = (((v >> 11) & 0x1F) * 255 / 31) as u8;
                let g = (((v >> 5) & 0x3F) * 255 / 63) as u8;
                let b = ((v & 0x1F) * 255 / 31) as u8;
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        9 => {
            // R16
            if data.len() < pixels * 2 {
                return None;
            }
            for i in 0..pixels {
                let v = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
                let c = (v >> 8) as u8;
                out[i * 4..i * 4 + 4].copy_from_slice(&[c, c, c, 255]);
            }
        }
        10 => decode_dxt1(width, height, data, &mut out)?,
        12 => decode_dxt5(width, height, data, &mut out)?,
        13 => {
            // RGBA4444
            if data.len() < pixels * 2 {
                return None;
            }
            for i in 0..pixels {
                let v = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
                let a = ((v & 0xF) * 17) as u8;
                let b = (((v >> 4) & 0xF) * 17) as u8;
                let g = (((v >> 8) & 0xF) * 17) as u8;
                let r = (((v >> 12) & 0xF) * 17) as u8;
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        14 => {
            // BGRA32
            if data.len() < pixels * 4 {
                return None;
            }
            for i in 0..pixels {
                let b = data[i * 4];
                let g = data[i * 4 + 1];
                let r = data[i * 4 + 2];
                let a = data[i * 4 + 3];
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        15 => {
            // RHalf
            if data.len() < pixels * 2 {
                return None;
            }
            for i in 0..pixels {
                let h = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
                let c = float_to_u8(f16_to_f32(h));
                out[i * 4..i * 4 + 4].copy_from_slice(&[c, c, c, 255]);
            }
        }
        16 => {
            // RGHalf
            if data.len() < pixels * 4 {
                return None;
            }
            for i in 0..pixels {
                let r = float_to_u8(f16_to_f32(u16::from_le_bytes([data[i * 4], data[i * 4 + 1]])));
                let g = float_to_u8(f16_to_f32(u16::from_le_bytes([data[i * 4 + 2], data[i * 4 + 3]])));
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, 0, 255]);
            }
        }
        17 => {
            // RGBAHalf
            if data.len() < pixels * 8 {
                return None;
            }
            for i in 0..pixels {
                let base = i * 8;
                let r = float_to_u8(f16_to_f32(u16::from_le_bytes([data[base], data[base + 1]])));
                let g = float_to_u8(f16_to_f32(u16::from_le_bytes([data[base + 2], data[base + 3]])));
                let b = float_to_u8(f16_to_f32(u16::from_le_bytes([data[base + 4], data[base + 5]])));
                let a = float_to_u8(f16_to_f32(u16::from_le_bytes([data[base + 6], data[base + 7]])));
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        18 => {
            // RFloat
            if data.len() < pixels * 4 {
                return None;
            }
            for i in 0..pixels {
                let v = f32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().ok()?);
                let c = float_to_u8(v);
                out[i * 4..i * 4 + 4].copy_from_slice(&[c, c, c, 255]);
            }
        }
        20 => {
            // RGBAFloat
            if data.len() < pixels * 16 {
                return None;
            }
            for i in 0..pixels {
                let b = i * 16;
                let r = float_to_u8(f32::from_le_bytes(data[b..b + 4].try_into().ok()?));
                let g = float_to_u8(f32::from_le_bytes(data[b + 4..b + 8].try_into().ok()?));
                let bl = float_to_u8(f32::from_le_bytes(data[b + 8..b + 12].try_into().ok()?));
                let a = float_to_u8(f32::from_le_bytes(data[b + 12..b + 16].try_into().ok()?));
                out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, bl, a]);
            }
        }
        25 => decode_bc7(width, height, data, &mut out)?,
        26 => decode_bc4(width, height, data, &mut out)?,
        27 => decode_bc5(width, height, data, &mut out)?,
        62 => {
            // RG16
            if data.len() < pixels * 2 {
                return None;
            }
            for i in 0..pixels {
                out[i * 4] = data[i * 2];
                out[i * 4 + 1] = data[i * 2 + 1];
                out[i * 4 + 2] = 0;
                out[i * 4 + 3] = 255;
            }
        }
        63 => {
            // R8
            if data.len() < pixels {
                return None;
            }
            for i in 0..pixels {
                let c = data[i];
                out[i * 4..i * 4 + 4].copy_from_slice(&[c, c, c, 255]);
            }
        }
        _ => return None,
    }
    Some(out)
}

fn float_to_u8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn rgb565_to_rgb8(c: u16) -> [u8; 3] {
    let r = (((c >> 11) & 0x1F) * 255 / 31) as u8;
    let g = (((c >> 5) & 0x3F) * 255 / 63) as u8;
    let b = ((c & 0x1F) * 255 / 31) as u8;
    [r, g, b]
}

fn decode_dxt_color_block(block: &[u8], dxt1_alpha: bool) -> [[u8; 4]; 4] {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let [r0, g0, b0] = rgb565_to_rgb8(c0);
    let [r1, g1, b1] = rgb565_to_rgb8(c1);

    let mut palette = [[0u8; 4]; 4];
    palette[0] = [r0, g0, b0, 255];
    palette[1] = [r1, g1, b1, 255];
    if c0 > c1 || !dxt1_alpha {
        palette[2] = [
            ((2 * r0 as u16 + r1 as u16) / 3) as u8,
            ((2 * g0 as u16 + g1 as u16) / 3) as u8,
            ((2 * b0 as u16 + b1 as u16) / 3) as u8,
            255,
        ];
        palette[3] = [
            ((r0 as u16 + 2 * r1 as u16) / 3) as u8,
            ((g0 as u16 + 2 * g1 as u16) / 3) as u8,
            ((b0 as u16 + 2 * b1 as u16) / 3) as u8,
            255,
        ];
    } else {
        palette[2] = [
            ((r0 as u16 + r1 as u16) / 2) as u8,
            ((g0 as u16 + g1 as u16) / 2) as u8,
            ((b0 as u16 + b1 as u16) / 2) as u8,
            255,
        ];
        palette[3] = [0, 0, 0, 0];
    }
    palette
}

fn decode_bc_scalar_block(block: &[u8]) -> [u8; 16] {
    let a0 = block[0] as u16;
    let a1 = block[1] as u16;
    let mut table = [0u8; 8];
    table[0] = a0 as u8;
    table[1] = a1 as u8;
    if a0 > a1 {
        for i in 1..=6 {
            table[i + 1] = (((7 - i as u16) * a0 + i as u16 * a1) / 7) as u8;
        }
    } else {
        for i in 1..=4 {
            table[i + 1] = (((5 - i as u16) * a0 + i as u16 * a1) / 5) as u8;
        }
        table[6] = 0;
        table[7] = 255;
    }

    let mut bits = 0u64;
    for i in 0..6 {
        bits |= (block[2 + i] as u64) << (8 * i);
    }

    let mut out = [0u8; 16];
    for i in 0..16 {
        let idx = ((bits >> (3 * i)) & 0x7) as usize;
        out[i] = table[idx];
    }
    out
}

fn decode_dxt1(width: u32, height: u32, data: &[u8], out: &mut [u8]) -> Option<()> {
    let bw = (width + 3) / 4;
    let bh = (height + 3) / 4;
    let mut offset = 0usize;
    for by in 0..bh {
        for bx in 0..bw {
            if offset + 8 > data.len() {
                return None;
            }
            let block = &data[offset..offset + 8];
            offset += 8;
            let palette = decode_dxt_color_block(&block[0..4], true);
            let idx_bits = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x < width && y < height {
                        let c_idx = ((idx_bits >> (2 * (py * 4 + px))) & 0x3) as usize;
                        let dst = ((y * width + x) * 4) as usize;
                        out[dst..dst + 4].copy_from_slice(&palette[c_idx]);
                    }
                }
            }
        }
    }
    Some(())
}

fn decode_dxt5(width: u32, height: u32, data: &[u8], out: &mut [u8]) -> Option<()> {
    let bw = (width + 3) / 4;
    let bh = (height + 3) / 4;
    let mut offset = 0usize;
    for by in 0..bh {
        for bx in 0..bw {
            if offset + 16 > data.len() {
                return None;
            }
            let block = &data[offset..offset + 16];
            offset += 16;
            let alphas = decode_bc_scalar_block(&block[0..8]);
            let palette = decode_dxt_color_block(&block[8..12], false);
            let idx_bits = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x < width && y < height {
                        let p_i = (py * 4 + px) as usize;
                        let c_idx = ((idx_bits >> (2 * p_i)) & 0x3) as usize;
                        let mut rgba = palette[c_idx];
                        rgba[3] = alphas[p_i];
                        let dst = ((y * width + x) * 4) as usize;
                        out[dst..dst + 4].copy_from_slice(&rgba);
                    }
                }
            }
        }
    }
    Some(())
}

fn decode_bc7(width: u32, height: u32, data: &[u8], out: &mut [u8]) -> Option<()> {
    let pixels = (width as usize).checked_mul(height as usize)?;
    let mut bgra_u32 = vec![0u32; pixels];
    texture2ddecoder::decode_bc7(data, width as usize, height as usize, &mut bgra_u32).ok()?;
    for (i, &px) in bgra_u32.iter().enumerate() {
        let b = (px & 0xFF) as u8;
        let g = ((px >> 8) & 0xFF) as u8;
        let r = ((px >> 16) & 0xFF) as u8;
        let a = ((px >> 24) & 0xFF) as u8;
        out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
    }
    Some(())
}

fn decode_bc4(width: u32, height: u32, data: &[u8], out: &mut [u8]) -> Option<()> {
    let bw = (width + 3) / 4;
    let bh = (height + 3) / 4;
    let mut offset = 0usize;
    for by in 0..bh {
        for bx in 0..bw {
            if offset + 8 > data.len() {
                return None;
            }
            let vals = decode_bc_scalar_block(&data[offset..offset + 8]);
            offset += 8;
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x < width && y < height {
                        let v = vals[(py * 4 + px) as usize];
                        let dst = ((y * width + x) * 4) as usize;
                        out[dst..dst + 4].copy_from_slice(&[v, v, v, 255]);
                    }
                }
            }
        }
    }
    Some(())
}

fn decode_bc5(width: u32, height: u32, data: &[u8], out: &mut [u8]) -> Option<()> {
    let bw = (width + 3) / 4;
    let bh = (height + 3) / 4;
    let mut offset = 0usize;
    for by in 0..bh {
        for bx in 0..bw {
            if offset + 16 > data.len() {
                return None;
            }
            let rs = decode_bc_scalar_block(&data[offset..offset + 8]);
            let gs = decode_bc_scalar_block(&data[offset + 8..offset + 16]);
            offset += 16;
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x < width && y < height {
                        let p_i = (py * 4 + px) as usize;
                        let r = rs[p_i];
                        let g = gs[p_i];
                        // Reconstruct Z for tangent-space normal maps when possible
                        let nx = (r as f32 / 255.0) * 2.0 - 1.0;
                        let ny = (g as f32 / 255.0) * 2.0 - 1.0;
                        let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
                        let b = ((nz * 0.5 + 0.5) * 255.0).round() as u8;
                        let dst = ((y * width + x) * 4) as usize;
                        out[dst..dst + 4].copy_from_slice(&[r, g, b, 255]);
                    }
                }
            }
        }
    }
    Some(())
}
