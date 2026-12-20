use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde::Serialize;

use crate::binary::BinaryReader;
use crate::unity::meta::deterministic_guid;

#[derive(Debug, Clone)]
pub struct ParsedSprite {
    pub path_id: i64,
    pub name: String,
    pub rect: [f32; 4],   // x, y, width, height
    pub border: [f32; 4], // x=left, y=bottom, z=right, w=top
    pub pixels_to_units: f32,
    pub pivot: [f32; 2],  // normalized x, y
    pub texture_file_id: i32,
    pub texture_path_id: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DecodedKeyframe {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct GenericBindingInfo {
    pub path: u32,
    pub attribute: u32,
    pub type_id: u32,
    pub custom_type: u8,
    pub is_pptr_curve: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DecodedAnimationClip {
    pub name: String,
    pub legacy: bool,
    pub compressed: bool,
    pub sample_rate: f32,
    pub start_time: f32,
    pub stop_time: f32,
    pub loop_time: bool,
    pub byte_size: usize,
    pub streamed_curve_count: usize,
    pub streamed_keyframe_count: usize,
    pub dense_frame_count: usize,
    pub dense_curve_count: usize,
    pub constant_curve_count: usize,
    pub bindings: Vec<GenericBindingInfo>,
    pub streamed_curves: Vec<Vec<DecodedKeyframe>>,
    pub dense_sample_rate: f32,
    pub dense_begin_time: f32,
    pub dense_samples_preview: Vec<Vec<f32>>, // [curve][frame] (capped per curve for file size)
    pub constant_values: Vec<f32>,
}

/// Parses a Unity Sprite (ClassID 213) object (Unity 2017–6000.x).
pub fn parse_sprite(data: &[u8], big_endian: bool, path_id: i64) -> Result<ParsedSprite, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;
    let rx = r.read_f32()?;
    let ry = r.read_f32()?;
    let rw = r.read_f32()?;
    let rh = r.read_f32()?;
    let _off_x = r.read_f32()?;
    let _off_y = r.read_f32()?;
    let bl = r.read_f32()?;
    let bb = r.read_f32()?;
    let br = r.read_f32()?;
    let bt = r.read_f32()?;
    let pixels_to_units = r.read_f32()?;
    let px = r.read_f32()?;
    let py = r.read_f32()?;
    let _extrude = r.read_u32()?;
    // m_IsPolygon (bool + align4) is absent in Unity 6000.x; detect cleanly!
    let after_extrude = r.pos();

    let mut texture_file_id = 0i32;
    let mut texture_path_id = 0i64;

    // In Sprite: m_RenderDataKey (16-byte GUID + i64), m_AtlasTags (vector<string>),
    // m_SpriteAtlas (PPtr), m_RD.texture (PPtr).
    // Check both layouts (with and without m_IsPolygon 4-byte align)
    for skip_poly in [0usize, 4usize] {
        let mut sr = BinaryReader::new(data, big_endian);
        if sr.seek(after_extrude + skip_poly + 24).is_err() {
            continue;
        }
        let Ok(tag_cnt) = sr.read_i32() else { continue };
        if !(0..=64).contains(&tag_cnt) {
            continue;
        }
        let mut ok_tags = true;
        for _ in 0..tag_cnt {
            if sr.read_aligned_string().is_err() {
                ok_tags = false;
                break;
            }
        }
        if !ok_tags {
            continue;
        }
        // m_SpriteAtlas PPtr (12 bytes)
        let Ok(_atlas_fid) = sr.read_i32() else { continue };
        let Ok(_atlas_pid) = sr.read_i64() else { continue };
        // m_RD.texture PPtr (12 bytes)
        if let (Ok(tfid), Ok(tpid)) = (sr.read_i32(), sr.read_i64()) {
            if (0..=16).contains(&tfid) && tpid > 0 {
                texture_file_id = tfid;
                texture_path_id = tpid;
                break;
            }
        }
    }

    let ok_f = |v: f32, d: f32| if v.is_finite() { v } else { d };
    Ok(ParsedSprite {
        path_id,
        name,
        rect: [ok_f(rx, 0.0), ok_f(ry, 0.0), ok_f(rw, 0.0), ok_f(rh, 0.0)],
        border: [ok_f(bl, 0.0), ok_f(bb, 0.0), ok_f(br, 0.0), ok_f(bt, 0.0)],
        pixels_to_units: if pixels_to_units.is_finite() && pixels_to_units > 0.0 {
            pixels_to_units
        } else {
            100.0
        },
        pivot: [ok_f(px, 0.5), ok_f(py, 0.5)],
        texture_file_id,
        texture_path_id,
    })
}

/// Rewrites a Texture2D's `.png.meta` file with exact Unity `TextureImporter` sprite slicing data
/// (`spriteMode: 1` for single, `2` for multiple sprite sheet rectangles, pivots, borders, PPU).
pub fn write_texture_meta_with_sprites(
    tex_path: &Path,
    guid_key: &str,
    sprites: &[ParsedSprite],
) -> Result<(), String> {
    let meta_path = format!("{}.meta", tex_path.display());
    let guid = deterministic_guid(guid_key);
    let is_multi = sprites.len() > 1;
    let first = &sprites[0];
    let ppu = first.pixels_to_units;

    let mut out = String::new();
    let _ = writeln!(out, "fileFormatVersion: 2");
    let _ = writeln!(out, "guid: {guid}");
    let _ = writeln!(out, "TextureImporter:");
    let _ = writeln!(out, "  internalIDToNameTable:");
    for sp in sprites {
        let iid = sprite_internal_id(&sp.name, sp.path_id);
        let _ = writeln!(out, "  - first:");
        let _ = writeln!(out, "      213: {iid}");
        let _ = writeln!(out, "    second: {}", escape_yaml(&sp.name));
    }
    let _ = writeln!(out, "  externalObjects: {{}}");
    let _ = writeln!(out, "  serializedVersion: 12");
    let _ = writeln!(out, "  mipmapLimitGroupName: ");
    let _ = writeln!(out, "  pSDRemoveMatte: 0");
    let _ = writeln!(out, "  isReadable: 1");
    let _ = writeln!(out, "  alphaIsTransparency: 1");
    let _ = writeln!(out, "  textureType: 8");
    let _ = writeln!(out, "  spriteMode: {}", if is_multi { 2 } else { 1 });
    let _ = writeln!(out, "  spritePixelsToUnits: {ppu}");
    let _ = writeln!(
        out,
        "  spriteBorder: {{x: {}, y: {}, z: {}, w: {}}}",
        first.border[0], first.border[1], first.border[2], first.border[3]
    );
    let _ = writeln!(
        out,
        "  spritePivot: {{x: {}, y: {}}}",
        first.pivot[0], first.pivot[1]
    );
    let _ = writeln!(out, "  spriteSheet:");
    let _ = writeln!(out, "    serializedVersion: 2");
    let _ = writeln!(out, "    sprites:");
    for sp in sprites {
        let iid = sprite_internal_id(&sp.name, sp.path_id);
        let _ = writeln!(out, "    - serializedVersion: 2");
        let _ = writeln!(out, "      name: {}", escape_yaml(&sp.name));
        let _ = writeln!(out, "      rect:");
        let _ = writeln!(out, "        serializedVersion: 2");
        let _ = writeln!(out, "        x: {}", sp.rect[0]);
        let _ = writeln!(out, "        y: {}", sp.rect[1]);
        let _ = writeln!(out, "        width: {}", sp.rect[2]);
        let _ = writeln!(out, "        height: {}", sp.rect[3]);
        let _ = writeln!(out, "      alignment: 9");
        let _ = writeln!(out, "      pivot: {{x: {}, y: {}}}", sp.pivot[0], sp.pivot[1]);
        let _ = writeln!(
            out,
            "      border: {{x: {}, y: {}, z: {}, w: {}}}",
            sp.border[0], sp.border[1], sp.border[2], sp.border[3]
        );
        let _ = writeln!(out, "      outline: []");
        let _ = writeln!(out, "      physicsShape: []");
        let _ = writeln!(out, "      tessellationDetail: 0");
        let _ = writeln!(out, "      internalID: {iid}");
    }

    fs::write(&meta_path, out).map_err(|e| format!("failed to write sprite meta {meta_path}: {e}"))
}

fn sprite_internal_id(name: &str, path_id: i64) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (path_id as u64);
    for b in name.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    ((h & 0x7FFF_FFFF_FFFF_FFFF) as i64).max(1)
}

/// Decodes Unity AnimationClip (ClassID 74), including `StreamedClip`, `DenseClip`, `ConstantClip`,
/// and `m_ClipBindingConstant.genericBindings`!
pub fn decode_animation_clip(data: &[u8], big_endian: bool) -> Result<DecodedAnimationClip, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;
    let legacy = r.read_bool().unwrap_or(false);
    let compressed = r.read_bool().unwrap_or(false);
    let _use_hq = r.read_bool().unwrap_or(true);
    r.align4()?;

    let mut sample_rate = 30.0f32;
    let mut all_empty = true;
    for _ in 0..7 {
        match r.read_i32() {
            Ok(0) => continue,
            _ => {
                all_empty = false;
                break;
            }
        }
    }
    if all_empty {
        if let Ok(sr) = r.read_f32() {
            if sr.is_finite() && (1.0..=240.0).contains(&sr) {
                sample_rate = sr;
            }
        }
    }

    // Read wrapMode + Bounds (28 bytes) -> m_MuscleClipSize
    let _wrap = r.read_i32().unwrap_or(0);
    let _ = r.skip(24);
    let muscle_clip_size = r.read_u32().unwrap_or(0) as usize;
    let muscle_clip_start = r.pos();

    // Parse m_Clip (StreamedClip + DenseClip + ConstantClip) by reading directly from the MuscleClip blob.
    let mut streamed_curves: Vec<Vec<DecodedKeyframe>> = Vec::new();
    let mut dense_frame_count = 0usize;
    let mut dense_curve_count = 0usize;
    let mut dense_sample_rate = sample_rate;
    let mut dense_begin_time = 0.0f32;
    let mut dense_samples_preview: Vec<Vec<f32>> = Vec::new();
    let mut constant_values: Vec<f32> = Vec::new();
    let mut start_time = 0.0f32;
    let mut stop_time = 1.0f32;
    let mut loop_time = false;

    // Try exact sequential StreamedClip -> DenseClip -> ConstantClip first
    if muscle_clip_size > 32 && muscle_clip_start + muscle_clip_size <= data.len() {
        let mblob = &data[muscle_clip_start..muscle_clip_start + muscle_clip_size];
        if let Some((sc_off, sc_curves)) = find_and_decode_streamed_clip(mblob, big_endian) {
            streamed_curves = sc_curves;
            if let Some((df, dc, dsr, bt, prev, consts)) = read_dense_and_const(mblob, sc_off, sample_rate, big_endian) {
                dense_frame_count = df;
                dense_curve_count = dc;
                dense_sample_rate = dsr;
                dense_begin_time = bt;
                dense_samples_preview = prev;
                constant_values = consts;
            }
        }
    }

    // Fallback: scan entire clip body for a valid DenseClip (e.g. Unity 6.x clips where StreamedClip is empty or DeltaPose differs)
    if dense_frame_count == 0 && streamed_curves.is_empty() && data.len() > 128 {
        if let Some((df, dc, dsr, bt, prev, consts)) = scan_for_dense_clip(data, sample_rate, big_endian) {
            dense_frame_count = df;
            dense_curve_count = dc;
            dense_sample_rate = dsr;
            dense_begin_time = bt;
            dense_samples_preview = prev;
            constant_values = consts;
        }
    }

    // Parse GenericBindings from m_ClipBindingConstant in the tail of the clip
    let bindings = parse_tail_bindings(data, big_endian);

    // Clip duration from AnimationClipSettings or decoded streamed/dense clips
    let mut max_t = 0.0f32;
    for curve in &streamed_curves {
        if let Some(last) = curve.last() {
            if last.time.is_finite() && last.time > max_t && last.time < 600.0 {
                max_t = last.time;
            }
        }
    }
    if dense_frame_count > 1 && dense_sample_rate > 0.0 {
        let dt = dense_begin_time + (dense_frame_count as f32 - 1.0) / dense_sample_rate;
        if dt.is_finite() && dt > max_t && dt < 600.0 {
            max_t = dt;
        }
    }
    if max_t > 0.0 {
        stop_time = max_t;
    }

    // Refine start/stop/loop from tail AnimationClipSettings when recognizable
    if data.len() >= 160 {
        let tail = data.len().saturating_sub(200);
        for off in (tail..data.len().saturating_sub(24)).step_by(4) {
            let st = f32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
            let en = f32::from_le_bytes([data[off + 4], data[off + 5], data[off + 6], data[off + 7]]);
            if st == 0.0 && en.is_finite() && en > 0.05 && en < 300.0 {
                start_time = st;
                if stop_time == 1.0 {
                    stop_time = en;
                }
                if off + 20 < data.len() && data[off + 20] <= 1 {
                    loop_time = data[off + 20] == 1;
                }
                break;
            }
        }
    }

    let streamed_curve_count = streamed_curves.len();
    let streamed_keyframe_count: usize = streamed_curves.iter().map(|c| c.len()).sum();

    Ok(DecodedAnimationClip {
        name,
        legacy,
        compressed,
        sample_rate,
        start_time,
        stop_time,
        loop_time,
        byte_size: data.len(),
        streamed_curve_count,
        streamed_keyframe_count,
        dense_frame_count,
        dense_curve_count,
        constant_curve_count: constant_values.len(),
        bindings,
        streamed_curves,
        dense_sample_rate,
        dense_begin_time,
        dense_samples_preview,
        constant_values,
    })
}

/// Locates and decodes Unity's `StreamedClip` inside `ClipMuscleConstant`,
/// returning `(offset_right_after_streamed_clip, per_curve_keyframes)`.
fn find_and_decode_streamed_clip(
    mblob: &[u8],
    big_endian: bool,
) -> Option<(usize, Vec<Vec<DecodedKeyframe>>)> {
    // Primary strategy (100% deterministic across all Unity 5–6 versions):
    // Anchor on StreamedClip's trailing sentinel frame (`+Infinity`, `numKeys = 0`, `curveCount`)
    // immediately followed by a valid `DenseClip` header!
    let pos_inf_bytes = if big_endian {
        [0x7F, 0x80, 0x00, 0x00]
    } else {
        [0x00, 0x00, 0x80, 0x7F]
    };
    let max_scan = mblob.len().saturating_sub(32);
    for sentinel in (8..max_scan).step_by(4) {
        if mblob[sentinel..sentinel + 4] != pos_inf_bytes {
            continue;
        }
        let mut sr = BinaryReader::new(mblob, big_endian);
        if sr.seek(sentinel + 4).is_err() {
            continue;
        }
        let Ok(num_keys) = sr.read_u32() else { continue };
        if num_keys != 0 {
            continue;
        }
        let Ok(curve_count) = sr.read_u32() else { continue };
        if curve_count == 0 || curve_count > 10_000 {
            continue;
        }
        let dense_off = sr.pos();
        // Verify DenseClip header immediately follows
        let (Ok(df), Ok(dc), Ok(dsr), Ok(bt), Ok(sl)) = (
            sr.read_u32(),
            sr.read_u32(),
            sr.read_f32(),
            sr.read_f32(),
            sr.read_u32(),
        ) else {
            continue;
        };
        if !(dsr.is_finite()
            && (1.0..=240.0).contains(&dsr)
            && bt.is_finite()
            && (-1.0..=60.0).contains(&bt)
            && sl == df.saturating_mul(dc))
        {
            continue;
        }
        // Now find the matching StreamedClip data length word before `sentinel + 8`
        let data_end = sentinel + 8;
        let search_limit = data_end.min(mblob.len());
        for start in (0..search_limit.saturating_sub(8)).step_by(4) {
            let mut lr = BinaryReader::new(mblob, big_endian);
            if lr.seek(start).is_err() {
                break;
            }
            let Ok(dl) = lr.read_u32() else { break };
            let dl_bytes = (dl as usize).saturating_mul(4);
            if start + 4 + dl_bytes != data_end {
                continue;
            }
            let mut words = Vec::with_capacity(dl as usize);
            let mut ok = true;
            for _ in 0..dl {
                if let Ok(w) = lr.read_u32() {
                    words.push(w);
                } else {
                    ok = false;
                    break;
                }
            }
            if ok {
                if let Some(curves) = decode_streamed_frames(&words, curve_count as usize) {
                    return Some((dense_off, curves));
                }
            }
        }
        // Even if StreamedClip start wasn't matched, return DenseClip offset cleanly
        return Some((dense_off, vec![Vec::new(); (curve_count as usize).min(2048)]));
    }

    // Fallback forward scan for older clips
    let limit = mblob.len().min(8192);
    for off in (0..limit).step_by(4) {
        let mut r = BinaryReader::new(mblob, big_endian);
        if r.seek(off).is_err() {
            break;
        }
        let Ok(data_len) = r.read_u32() else { break };
        let dl = data_len as usize;
        if dl < 4 || dl > mblob.len() / 4 || r.remaining() < dl * 4 + 4 {
            continue;
        }
        let curve_cnt_off = off + 4 + dl * 4;
        let mut cr = BinaryReader::new(mblob, big_endian);
        if cr.seek(curve_cnt_off).is_err() {
            continue;
        }
        let Ok(curve_count) = cr.read_u32() else { continue };
        if curve_count == 0 || curve_count > 10_000 {
            continue;
        }
        let mut raw_u32 = Vec::with_capacity(dl);
        let mut ok = true;
        for _ in 0..dl {
            if let Ok(v) = r.read_u32() {
                raw_u32.push(v);
            } else {
                ok = false;
                break;
            }
        }
        if !ok || raw_u32.len() < 2 {
            continue;
        }
        let t0 = f32::from_bits(raw_u32[0]);
        let k0 = raw_u32[1] as usize;
        if !(t0 == f32::NEG_INFINITY || (t0.is_finite() && (-1.0..=600.0).contains(&t0))) {
            continue;
        }
        if k0 > curve_count as usize {
            continue;
        }
        if let Some(curves) = decode_streamed_frames(&raw_u32, curve_count as usize) {
            return Some((curve_cnt_off + 4, curves));
        }
    }
    None
}

fn decode_streamed_frames(words: &[u32], curve_count: usize) -> Option<Vec<Vec<DecodedKeyframe>>> {
    let mut curves: Vec<Vec<DecodedKeyframe>> = vec![Vec::new(); curve_count.min(2048)];
    let mut pos = 0usize;
    let mut frames_ok = 0usize;
    while pos + 2 <= words.len() {
        let time = f32::from_bits(words[pos]);
        let num_keys = words[pos + 1] as usize;
        pos += 2;
        if pos + num_keys * 5 > words.len() {
            return None;
        }
        if time.is_finite() && (-1.0..=600.0).contains(&time) {
            for _ in 0..num_keys {
                let idx = words[pos] as usize;
                let c0 = f32::from_bits(words[pos + 1]); // coeff[0] (cubic)
                let c1 = f32::from_bits(words[pos + 2]); // coeff[1] (quad)
                let c2 = f32::from_bits(words[pos + 3]); // coeff[2] (outSlope)
                let val = f32::from_bits(words[pos + 4]); // value
                pos += 5;
                if idx < curves.len() && curves[idx].len() < 500 && val.is_finite() {
                    let _ = (c0, c1);
                    curves[idx].push(DecodedKeyframe {
                        time,
                        value: val,
                        in_slope: if c2.is_finite() { c2 } else { 0.0 },
                        out_slope: if c2.is_finite() { c2 } else { 0.0 },
                    });
                }
            }
        } else {
            pos += num_keys * 5;
        }
        frames_ok += 1;
    }
    if frames_ok >= 1 && pos == words.len() {
        Some(curves)
    } else {
        None
    }
}

fn read_dense_and_const(
    buf: &[u8],
    off: usize,
    fallback_sr: f32,
    big_endian: bool,
) -> Option<(usize, usize, f32, f32, Vec<Vec<f32>>, Vec<f32>)> {
    let mut dr = BinaryReader::new(buf, big_endian);
    dr.seek(off).ok()?;
    let frame_cnt = dr.read_i32().ok()?;
    let curve_cnt = dr.read_i32().ok()?;
    let dsr = dr.read_f32().ok()?;
    let btime = dr.read_f32().ok()?;
    let samp_len = dr.read_i32().ok()?;
    if frame_cnt < 0
        || curve_cnt < 0
        || samp_len < 0
        || samp_len > 2_000_000
        || dr.remaining() < (samp_len as usize) * 4
    {
        return None;
    }
    let df = frame_cnt as usize;
    let dc = curve_cnt as usize;
    let dsr = if dsr.is_finite() && dsr > 0.0 { dsr } else { fallback_sr };
    let bt = if btime.is_finite() { btime } else { 0.0 };
    let mut all_samples = Vec::with_capacity(samp_len as usize);
    for _ in 0..samp_len {
        let v = dr.read_f32().unwrap_or(0.0);
        all_samples.push(if v.is_finite() { v } else { 0.0 });
    }
    let c_lim = dc.min(128);
    let f_lim = df.min(120);
    let mut preview = Vec::with_capacity(c_lim);
    for c in 0..c_lim {
        let mut track = Vec::with_capacity(f_lim);
        for f in 0..f_lim {
            if let Some(&v) = all_samples.get(f * dc + c) {
                track.push(v);
            }
        }
        preview.push(track);
    }
    let mut consts = Vec::new();
    if let Ok(const_cnt) = dr.read_i32() {
        if const_cnt >= 0 && const_cnt <= 100_000 && dr.remaining() >= (const_cnt as usize) * 4 {
            let lim = (const_cnt as usize).min(512);
            for i in 0..(const_cnt as usize) {
                let v = dr.read_f32().unwrap_or(0.0);
                if i < lim {
                    consts.push(if v.is_finite() { v } else { 0.0 });
                }
            }
        }
    }
    Some((df, dc, dsr, bt, preview, consts))
}

fn scan_for_dense_clip(
    data: &[u8],
    fallback_sr: f32,
    big_endian: bool,
) -> Option<(usize, usize, f32, f32, Vec<Vec<f32>>, Vec<f32>)> {
    let mut best: Option<(usize, usize, f32, f32, Vec<Vec<f32>>, Vec<f32>)> = None;
    let mut best_samples = 0usize;
    let max_off = data.len().saturating_sub(24);
    for off in (0x40..max_off).step_by(4) {
        let mut r = BinaryReader::new(data, big_endian);
        if r.seek(off).is_err() {
            break;
        }
        let (Ok(fc), Ok(cc), Ok(sr), Ok(bt), Ok(sl)) = (
            r.read_u32(),
            r.read_u32(),
            r.read_f32(),
            r.read_f32(),
            r.read_u32(),
        ) else {
            break;
        };
        if fc >= 2
            && fc <= 20_000
            && cc >= 1
            && cc <= 5_000
            && sr.is_finite()
            && (1.0..=240.0).contains(&sr)
            && bt.is_finite()
            && (-1.0..=60.0).contains(&bt)
            && sl == fc.saturating_mul(cc)
            && (sl as usize) > best_samples
            && (sl as usize) <= data.len() / 4
        {
            if let Some(parsed) = read_dense_and_const(data, off, fallback_sr, big_endian) {
                best_samples = sl as usize;
                best = Some(parsed);
            }
        }
    }
    best
}

fn parse_tail_bindings(data: &[u8], big_endian: bool) -> Vec<GenericBindingInfo> {
    // Unity 6 (6000.x): 32-byte GenericBinding stride (extra 4-byte padding/flags).
    // Unity 2017–2022: 28-byte GenericBinding stride.
    let mut out = Vec::new();
    let scan_start = data.len().saturating_sub(32768);
    for stride in [32usize, 28usize] {
        for off in (scan_start..data.len().saturating_sub(stride + 4)).step_by(4) {
            let mut r = BinaryReader::new(data, big_endian);
            if r.seek(off).is_err() {
                break;
            }
            let Ok(cnt) = r.read_i32() else { continue };
            if !(1..=1024).contains(&cnt) || r.remaining() < (cnt as usize) * stride {
                continue;
            }
            let mut found = Vec::with_capacity(cnt as usize);
            let mut valid = true;
            for _ in 0..cnt {
                let bpos = r.pos();
                let (Ok(path), Ok(attr), Ok(sfid), Ok(spid), Ok(type_id), Ok(ctype), Ok(is_pptr), Ok(is_int)) = (
                    r.read_u32(),
                    r.read_u32(),
                    r.read_i32(),
                    r.read_i64(),
                    r.read_u32(),
                    r.read_u8(),
                    r.read_u8(),
                    r.read_u8(),
                ) else {
                    valid = false;
                    break;
                };
                if r.seek(bpos + stride).is_err() {
                    valid = false;
                    break;
                }
                if !(sfid == 0 && spid >= 0 && type_id > 0 && type_id <= 1000 && is_pptr <= 1 && is_int <= 1) {
                    valid = false;
                    break;
                }
                found.push(GenericBindingInfo {
                    path,
                    attribute: attr,
                    type_id,
                    custom_type: ctype,
                    is_pptr_curve: is_pptr != 0,
                });
            }
            if valid && found.len() > out.len() {
                out = found;
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// Writes an importable Unity `.anim` YAML clip with real bindings and decoded keyframe curves!
pub fn write_decoded_animation_yaml(
    anim_path: &Path,
    clip: &DecodedAnimationClip,
    guid_key: &str,
) -> Result<(), String> {
    let mut y = String::new();
    let _ = writeln!(y, "%YAML 1.1");
    let _ = writeln!(y, "%TAG !u! tag:unity3d.com,2011:");
    let _ = writeln!(y, "--- !u!74 &7400000");
    let _ = writeln!(y, "AnimationClip:");
    let _ = writeln!(y, "  m_ObjectHideFlags: 0");
    let _ = writeln!(y, "  m_Name: {}", escape_yaml(&clip.name));
    let _ = writeln!(y, "  serializedVersion: 7");
    let _ = writeln!(y, "  m_Legacy: {}", if clip.legacy { 1 } else { 0 });
    let _ = writeln!(y, "  m_Compressed: {}", if clip.compressed { 1 } else { 0 });
    let _ = writeln!(y, "  m_UseHighQualityCurve: 1");
    let _ = writeln!(y, "  m_SampleRate: {}", clip.sample_rate);
    let _ = writeln!(y, "  m_WrapMode: 0");

    // Emit up to 64 decoded float curves from StreamedClip directly into Unity's m_FloatCurves
    let non_empty: Vec<(usize, &Vec<DecodedKeyframe>)> = clip
        .streamed_curves
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.is_empty())
        .take(64)
        .collect();
    if non_empty.is_empty() && !clip.dense_samples_preview.is_empty() {
        let _ = writeln!(y, "  m_FloatCurves:");
        let dt = if clip.dense_sample_rate > 0.0 {
            1.0 / clip.dense_sample_rate
        } else {
            1.0 / 30.0
        };
        for (c_idx, vals) in clip.dense_samples_preview.iter().take(64).enumerate() {
            let binding = clip.bindings.get(c_idx);
            let attr = binding
                .map(|b| format!("curve_{}_attr_{}", c_idx, b.attribute))
                .unwrap_or_else(|| format!("curve_{c_idx}"));
            let path = binding
                .map(|b| format!("hash_{:08x}", b.path))
                .unwrap_or_default();
            let _ = writeln!(y, "  - serializedVersion: 2");
            let _ = writeln!(y, "    curve:");
            let _ = writeln!(y, "      serializedVersion: 2");
            let _ = writeln!(y, "      m_Curve:");
            for (f_idx, &v) in vals.iter().take(120).enumerate() {
                let t = clip.dense_begin_time + (f_idx as f32) * dt;
                let _ = writeln!(y, "      - serializedVersion: 3");
                let _ = writeln!(y, "        time: {t}");
                let _ = writeln!(y, "        value: {v}");
                let _ = writeln!(y, "        inSlope: 0");
                let _ = writeln!(y, "        outSlope: 0");
                let _ = writeln!(y, "        tangentMode: 0");
                let _ = writeln!(y, "        weightedMode: 0");
                let _ = writeln!(y, "        inWeight: 0.33333334");
                let _ = writeln!(y, "        outWeight: 0.33333334");
            }
            let _ = writeln!(y, "      m_PreInfinity: 2");
            let _ = writeln!(y, "      m_PostInfinity: 2");
            let _ = writeln!(y, "      m_RotationOrder: 4");
            let _ = writeln!(y, "    attribute: {attr}");
            let _ = writeln!(y, "    path: {path}");
            let safe_cid = match binding.map(|b| b.type_id).unwrap_or(95) {
                4 | 224 => 95,
                other => other,
            };
            let _ = writeln!(y, "    classID: {safe_cid}");
            let _ = writeln!(y, "    script: {{fileID: 0}}");
        }
    } else if non_empty.is_empty() {
        let _ = writeln!(y, "  m_FloatCurves: []");
    } else {
        let _ = writeln!(y, "  m_FloatCurves:");
        for (c_idx, keys) in non_empty {
            let binding = clip.bindings.get(c_idx);
            let attr = binding.map(|b| format!("curve_{}_attr_{}", c_idx, b.attribute)).unwrap_or_else(|| format!("curve_{c_idx}"));
            let path = binding.map(|b| format!("hash_{:08x}", b.path)).unwrap_or_default();
            let _ = writeln!(y, "  - serializedVersion: 2");
            let _ = writeln!(y, "    curve:");
            let _ = writeln!(y, "      serializedVersion: 2");
            let _ = writeln!(y, "      m_Curve:");
            for kf in keys.iter().take(120) {
                let _ = writeln!(y, "      - serializedVersion: 3");
                let _ = writeln!(y, "        time: {}", kf.time);
                let _ = writeln!(y, "        value: {}", kf.value);
                let _ = writeln!(y, "        inSlope: {}", kf.in_slope);
                let _ = writeln!(y, "        outSlope: {}", kf.out_slope);
                let _ = writeln!(y, "        tangentMode: 0");
                let _ = writeln!(y, "        weightedMode: 0");
                let _ = writeln!(y, "        inWeight: 0.33333334");
                let _ = writeln!(y, "        outWeight: 0.33333334");
            }
            let _ = writeln!(y, "      m_PreInfinity: 2");
            let _ = writeln!(y, "      m_PostInfinity: 2");
            let _ = writeln!(y, "      m_RotationOrder: 4");
            let _ = writeln!(y, "    attribute: {attr}");
            let _ = writeln!(y, "    path: {path}");
            let safe_cid = match binding.map(|b| b.type_id).unwrap_or(95) {
                4 | 224 => 95,
                other => other,
            };
            let _ = writeln!(y, "    classID: {safe_cid}");
            let _ = writeln!(y, "    script: {{fileID: 0}}");
        }
    }

    let _ = writeln!(y, "  m_ClipBindingConstant:");
    if clip.bindings.is_empty() {
        let _ = writeln!(y, "    genericBindings: []");
    } else {
        let _ = writeln!(y, "    genericBindings:");
        for b in clip.bindings.iter().take(200) {
            let _ = writeln!(y, "    - serializedVersion: 2");
            let _ = writeln!(y, "      path: {}", b.path);
            let _ = writeln!(y, "      attribute: {}", b.attribute);
            let _ = writeln!(y, "      script: {{fileID: 0}}");
            let _ = writeln!(y, "      typeID: {}", b.type_id);
            let _ = writeln!(y, "      customType: {}", b.custom_type);
            let _ = writeln!(y, "      isPPtrCurve: {}", if b.is_pptr_curve { 1 } else { 0 });
        }
    }
    let _ = writeln!(y, "    pptrCurveMapping: []");
    let _ = writeln!(y, "  m_AnimationClipSettings:");
    let _ = writeln!(y, "    serializedVersion: 2");
    let _ = writeln!(y, "    m_StartTime: {}", clip.start_time);
    let _ = writeln!(y, "    m_StopTime: {}", clip.stop_time);
    let _ = writeln!(y, "    m_LoopTime: {}", if clip.loop_time { 1 } else { 0 });

    fs::write(anim_path, y).map_err(|e| format!("anim write failed: {e}"))?;
    crate::unity::meta::write_asset_meta(anim_path, guid_key)
}

fn escape_yaml(s: &str) -> String {
    s.replace('\n', " ").replace('\r', "").replace(':', "_")
}

#[allow(dead_code)]
pub fn group_sprites_by_texture(sprites: Vec<ParsedSprite>) -> HashMap<i64, Vec<ParsedSprite>> {
    let mut map: HashMap<i64, Vec<ParsedSprite>> = HashMap::new();
    for sp in sprites {
        if sp.texture_file_id == 0 && sp.texture_path_id != 0 {
            map.entry(sp.texture_path_id).or_default().push(sp);
        }
    }
    map
}
