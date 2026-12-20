use serde::Serialize;

use crate::binary::{read_u16_le, read_u32_le};

#[derive(Debug, Clone, Serialize)]
pub struct Il2CppReport {
    pub metadata_version: u32,
    pub string_literal_count: usize,
    pub images: Vec<String>,
    pub type_count: usize,
    pub method_count: usize,
    pub sample_types: Vec<Il2CppTypeSummary>,
    pub sample_strings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Il2CppTypeSummary {
    pub namespace: String,
    pub name: String,
    pub method_count: u16,
    pub field_count: u16,
    pub fields: Vec<String>,
    pub methods: Vec<String>,
}

const IL2CPP_MAGIC: u32 = 0xFAB1_1BAF;

/// Inspects a standard, unencrypted Unity IL2CPP `global-metadata.dat` file.
/// Supports classic v24–v35 (8-byte header pairs) AND Unity 6.6+ v100–v120 (12-byte header triplets, verified on v108).
/// Never attempts to decrypt or bypass obfuscated/encrypted metadata.
pub fn parse_il2cpp_metadata(data: &[u8]) -> Result<Il2CppReport, String> {
    if data.len() < 256 {
        return Err("global-metadata.dat is too small".into());
    }
    let sanity = read_u32_le(data, 0).ok_or("missing sanity magic")?;
    if sanity != IL2CPP_MAGIC {
        return Err(format!(
            "global-metadata.dat has non-standard magic (0x{sanity:08X}; possibly encrypted/obfuscated) — skipped"
        ));
    }
    let version = read_u32_le(data, 4).ok_or("missing metadata version")?;
    if (100..=120).contains(&version) {
        return parse_il2cpp_v10x(data, version);
    }
    if !(24..=35).contains(&version) {
        return Err(format!(
            "unsupported IL2CPP metadata version {version} (supported: 24–35, 100–120)"
        ));
    }
    parse_il2cpp_classic(data, version)
}

fn parse_il2cpp_v10x(data: &[u8], version: u32) -> Result<Il2CppReport, String> {
    if data.len() < 500 {
        return Err("global-metadata.dat (v10x) header truncated".into());
    }
    // 12-byte header triplets: (offset, size, count) starting at offset 8
    let read_triplet = |idx: usize| -> Result<(usize, usize, usize), String> {
        let base = 8 + idx * 12;
        let off = read_u32_le(data, base).ok_or("header offset EOF")? as usize;
        let sz = read_u32_le(data, base + 4).ok_or("header size EOF")? as usize;
        let cnt = read_u32_le(data, base + 8).ok_or("header count EOF")? as usize;
        Ok((off, sz, cnt))
    };

    let (sl_off, _sl_sz, sl_cnt) = read_triplet(0)?;
    let (sld_off, sld_sz, _sld_cnt) = read_triplet(1)?;
    let (str_off, str_sz, _str_cnt) = read_triplet(2)?;
    let (methods_off, methods_sz, methods_cnt) = read_triplet(5)?;
    let (fields_off, fields_sz, fields_cnt) = read_triplet(11)?;
    let (td_off, td_sz, td_cnt) = read_triplet(19)?;
    let (img_off, img_sz, img_cnt) = read_triplet(21)?;

    let str_heap = data
        .get(str_off..str_off.saturating_add(str_sz))
        .ok_or("v10x string heap out of bounds")?;
    let read_str = |index: u32| -> String {
        let s = index as usize;
        if s >= str_heap.len() {
            return String::new();
        }
        let mut e = s;
        while e < str_heap.len() && str_heap[e] != 0 {
            e += 1;
        }
        String::from_utf8_lossy(&str_heap[s..e]).into_owned()
    };

    // Images (stride 54 bytes, nameIndex u32 at +0)
    let mut images = Vec::new();
    let img_stride = if img_cnt > 0 { img_sz / img_cnt } else { 54 };
    if img_stride >= 8 && img_off + img_sz <= data.len() {
        for i in 0..img_cnt.min(2000) {
            if let Some(name_idx) = read_u32_le(data, img_off + i * img_stride) {
                let name = read_str(name_idx);
                if name.ends_with(".dll") || name.ends_with(".exe") {
                    images.push(name);
                }
            }
        }
    }

    // Fields (stride 10 bytes, nameIndex u32 at +0)
    let f_stride = if fields_cnt > 0 { fields_sz / fields_cnt } else { 10 };
    let read_field_name = |idx: usize| -> Option<String> {
        if f_stride < 4 || idx >= fields_cnt {
            return None;
        }
        let base = fields_off.checked_add(idx.checked_mul(f_stride)?)?;
        let name_idx = read_u32_le(data, base)?;
        let n = read_str(name_idx);
        if !n.is_empty() && !n.starts_with('<') && n.len() <= 128 {
            Some(n)
        } else {
            None
        }
    };

    // Methods (stride 30 bytes, nameIndex u32 at +0)
    let m_stride = if methods_cnt > 0 { methods_sz / methods_cnt } else { 30 };
    let read_method_name = |idx: usize| -> Option<String> {
        if m_stride < 4 || idx >= methods_cnt {
            return None;
        }
        let base = methods_off.checked_add(idx.checked_mul(m_stride)?)?;
        let name_idx = read_u32_le(data, base)?;
        let n = read_str(name_idx);
        if !n.is_empty() && !n.starts_with('<') && n != ".ctor" && n != ".cctor" && n.len() <= 128 {
            Some(n)
        } else {
            None
        }
    };

    // String literals (array of u32 offsets into stringLiteralData)
    let mut sample_strings = Vec::new();
    if let Some(sld_heap) = data.get(sld_off..sld_off.saturating_add(sld_sz)) {
        for i in 0..sl_cnt.saturating_sub(1).min(400) {
            if let (Some(a), Some(b)) = (
                read_u32_le(data, sl_off + i * 4),
                read_u32_le(data, sl_off + (i + 1) * 4),
            ) {
                let start = a as usize;
                let end = b as usize;
                if end > start && (end - start) <= 200 && end <= sld_heap.len() {
                    let s = String::from_utf8_lossy(&sld_heap[start..end])
                        .trim_matches('\0')
                        .to_string();
                    if s.len() >= 3 && s.chars().all(|c| !c.is_control() || c == '\n') {
                        sample_strings.push(s);
                    }
                }
            }
        }
    }

    // TypeDefinitions (stride 64 bytes in v108):
    // +0x00: nameIndex (u32)
    // +0x04: namespaceIndex (u32)
    // +0x14: fieldStart (u16)
    // +0x16: methodStart (u16)
    // +0x28: method_count (u16)
    // +0x2c: field_count (u16)
    let td_stride = if td_cnt > 0 { td_sz / td_cnt } else { 64 };
    let mut sample_types = Vec::new();
    if td_stride >= 48 && td_off + td_sz <= data.len() {
        for i in 0..td_cnt.min(12000) {
            let base = td_off + i * td_stride;
            let name = read_u32_le(data, base).map(read_str).unwrap_or_default();
            let namespace = read_u32_le(data, base + 4).map(read_str).unwrap_or_default();
            if name.is_empty()
                || name.starts_with('<')
                || name.len() > 128
                || !name.chars().all(|c| c.is_ascii_graphic())
            {
                continue;
            }
            let field_start = read_u16_le(data, base + 0x14).unwrap_or(0xFFFF);
            let method_start = read_u16_le(data, base + 0x16).unwrap_or(0xFFFF);
            let method_count = read_u16_le(data, base + 0x28).unwrap_or(0);
            let field_count = read_u16_le(data, base + 0x2C).unwrap_or(0);

            let mut fields = Vec::new();
            if field_start != 0xFFFF && field_count > 0 && field_count <= 256 {
                for f in 0..(field_count as usize) {
                    if let Some(fn_name) = read_field_name(field_start as usize + f) {
                        fields.push(fn_name);
                    }
                }
            }
            let mut methods = Vec::new();
            if method_start != 0xFFFF && method_count > 0 && method_count <= 256 {
                for m in 0..(method_count as usize) {
                    if let Some(mn_name) = read_method_name(method_start as usize + m) {
                        methods.push(mn_name);
                    }
                }
            }

            sample_types.push(Il2CppTypeSummary {
                namespace,
                name,
                method_count,
                field_count,
                fields,
                methods,
            });
        }
    }

    Ok(Il2CppReport {
        metadata_version: version,
        string_literal_count: sl_cnt,
        images,
        type_count: td_cnt,
        method_count: methods_cnt,
        sample_types,
        sample_strings,
    })
}

fn parse_il2cpp_classic(data: &[u8], version: u32) -> Result<Il2CppReport, String> {
    let read_pair = |idx: usize| -> Result<(usize, usize), String> {
        let base = 8 + idx * 8;
        let off = read_u32_le(data, base).ok_or("header offset EOF")? as usize;
        let sz = read_u32_le(data, base + 4).ok_or("header size EOF")? as usize;
        Ok((off, sz))
    };

    let (sl_off, sl_sz) = read_pair(0)?;
    let (sld_off, sld_sz) = read_pair(1)?;
    let (str_off, str_sz) = read_pair(2)?;

    let str_heap = data
        .get(str_off..str_off.saturating_add(str_sz))
        .ok_or("string heap out of bounds")?;
    let read_str = |index: u32| -> String {
        let s = index as usize;
        if s >= str_heap.len() {
            return String::new();
        }
        let mut e = s;
        while e < str_heap.len() && str_heap[e] != 0 {
            e += 1;
        }
        String::from_utf8_lossy(&str_heap[s..e]).into_owned()
    };

    let sl_count = sl_sz / 8;
    let sld_heap = data.get(sld_off..sld_off.saturating_add(sld_sz)).unwrap_or(&[]);
    let mut sample_strings = Vec::new();
    for i in 0..sl_count.min(400) {
        let b = sl_off + i * 8;
        if let (Some(len), Some(idx)) = (read_u32_le(data, b), read_u32_le(data, b + 4)) {
            let start = idx as usize;
            let end = start.saturating_add(len as usize);
            if len > 0 && len <= 200 && end <= sld_heap.len() {
                let s = String::from_utf8_lossy(&sld_heap[start..end]).into_owned();
                if !s.trim().is_empty() && !s.chars().any(|c| c.is_control() && c != '\n') {
                    sample_strings.push(s);
                }
            }
        }
    }

    let (methods_off, methods_sz) = read_pair(5).unwrap_or((0, 0));
    let (typedefs_off, typedefs_sz) = read_pair(19).unwrap_or((0, 0));
    let (images_off, images_sz) = read_pair(20).unwrap_or((0, 0));

    let image_struct_size = if version >= 27 { 40 } else { 44 };
    let mut images = Vec::new();
    if images_off > 0 && images_sz >= image_struct_size && images_off + images_sz <= data.len() {
        let count = (images_sz / image_struct_size).min(2000);
        for i in 0..count {
            if let Some(name_idx) = read_u32_le(data, images_off + i * image_struct_size) {
                let name = read_str(name_idx);
                if name.ends_with(".dll") || name.ends_with(".exe") {
                    images.push(name);
                }
            }
        }
    }

    let typedef_size = if version >= 27 { 88 } else { 96 };
    let mut sample_types = Vec::new();
    let mut type_count = 0usize;
    if typedefs_off > 0 && typedefs_sz >= typedef_size && typedefs_off + typedefs_sz <= data.len() {
        type_count = typedefs_sz / typedef_size;
        for i in 0..type_count.min(4000) {
            let base = typedefs_off + i * typedef_size;
            let name = read_u32_le(data, base).map(read_str).unwrap_or_default();
            let namespace = read_u32_le(data, base + 4).map(read_str).unwrap_or_default();
            if !name.is_empty()
                && !name.starts_with('<')
                && name.len() <= 128
                && name.chars().all(|c| c.is_ascii_graphic())
            {
                sample_types.push(Il2CppTypeSummary {
                    namespace,
                    name,
                    method_count: 0,
                    field_count: 0,
                    fields: Vec::new(),
                    methods: Vec::new(),
                });
            }
        }
    }

    let method_struct_size = if version >= 27 { 32 } else { 36 };
    let method_count = if methods_off > 0 && methods_sz >= method_struct_size {
        methods_sz / method_struct_size
    } else {
        0
    };

    Ok(Il2CppReport {
        metadata_version: version,
        string_literal_count: sl_count,
        images,
        type_count,
        method_count,
        sample_types,
        sample_strings,
    })
}
