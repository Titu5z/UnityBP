use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::binary::{read_u16_le, read_u32_le};

#[derive(Debug, Clone)]
pub struct NetTypeStub {
    pub namespace: String,
    pub name: String,
    pub kind: &'static str,
    pub fields: Vec<String>,
    pub methods: Vec<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct NetAssemblyInfo {
    pub assembly_name: String,
    pub types: Vec<NetTypeStub>,
}

/// Checks whether a DLL is likely user/game code rather than a Unity/BCL runtime library.
pub fn is_user_assembly(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem.is_empty() {
        return false;
    }
    if stem.starts_with("assembly-csharp") || stem.starts_with("assembly-unityscript") {
        return true;
    }
    let skip_prefixes = [
        "unityengine",
        "unity.",
        "system",
        "mscorlib",
        "mono.",
        "netstandard",
        "microsoft.",
        "nunit.",
        "newtonsoft.",
        "textmeshpro",
        "tmp_",
        "boo.",
        "accessibility",
        "icsharpcode.",
        "grpc.",
        "google.",
        "firebase.",
        "steamworks",
        "photon",
        "playfab",
        "fmod",
        "cinemachine",
    ];
    !skip_prefixes.iter().any(|p| stem.starts_with(p))
}

/// Searches standard local paths for an already-installed `ilspycmd` tool (never downloads anything).
pub fn find_ilspycmd() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where.exe").arg("ilspycmd").output() {
        if output.status.success() {
            if let Ok(text) = String::from_utf8(output.stdout) {
                if let Some(first) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
                    let p = PathBuf::from(first);
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let candidate = PathBuf::from(profile)
            .join(".dotnet")
            .join("tools")
            .join("ilspycmd.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

/// Invokes a user-installed `ilspycmd` executable to decompile a managed DLL into a C# project folder.
pub fn run_ilspycmd(ilspy: &Path, dll_path: &Path, out_dir: &Path) -> Result<usize, String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed to create output dir {}: {e}", out_dir.display()))?;

    let mut cmd = Command::new(ilspy);
    cmd.arg("-p").arg("-o").arg(out_dir).arg(dll_path);

    // Hide console window on Windows when launched from our GUI app
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let output = cmd
        .output()
        .map_err(|e| format!("failed to execute ilspycmd: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ilspycmd exited with {}: {}",
            output.status,
            stderr.trim()
        ));
    }

    let mut cs_count = 0usize;
    for entry in walkdir::WalkDir::new(out_dir).into_iter().flatten() {
        if entry.file_type().is_file()
            && entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("cs"))
                .unwrap_or(false)
        {
            cs_count += 1;
        }
    }
    Ok(cs_count)
}

/// Pure-Rust ECMA-335 (.NET metadata) reader for generating C# API stubs from Mono DLLs.
pub fn parse_dotnet_assembly(dll_bytes: &[u8], fallback_name: &str) -> Result<NetAssemblyInfo, String> {
    if dll_bytes.len() < 128 || &dll_bytes[..2] != b"MZ" {
        return Err("not a valid PE/.NET assembly (missing MZ header)".into());
    }
    let pe_off = read_u32_le(dll_bytes, 0x3C).ok_or("invalid PE offset")? as usize;
    if dll_bytes.get(pe_off..pe_off + 4) != Some(b"PE\0\0") {
        return Err("missing PE signature".into());
    }

    let num_sections = read_u16_le(dll_bytes, pe_off + 6).ok_or("missing section count")? as usize;
    let opt_hdr_size =
        read_u16_le(dll_bytes, pe_off + 20).ok_or("missing optional header size")? as usize;
    let opt_off = pe_off + 24;
    let opt_magic = read_u16_le(dll_bytes, opt_off).ok_or("missing PE optional magic")?;

    // CLR runtime header is DataDirectory[14]
    let dd_off = match opt_magic {
        0x10B => opt_off + 96,  // PE32
        0x20B => opt_off + 112, // PE32+
        _ => return Err("unknown PE optional header magic".into()),
    };
    let clr_rva = read_u32_le(dll_bytes, dd_off + 14 * 8).unwrap_or(0);
    if clr_rva == 0 {
        return Err("PE file does not contain a CLR/.NET metadata header".into());
    }

    // Parse section headers for RVA -> file offset mapping
    let sec_off = opt_off + opt_hdr_size;
    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let base = sec_off + i * 40;
        let virt_size = read_u32_le(dll_bytes, base + 8).unwrap_or(0);
        let virt_addr = read_u32_le(dll_bytes, base + 12).unwrap_or(0);
        let raw_size = read_u32_le(dll_bytes, base + 16).unwrap_or(0);
        let raw_ptr = read_u32_le(dll_bytes, base + 20).unwrap_or(0);
        sections.push((virt_addr, virt_size.max(raw_size), raw_ptr, raw_size));
    }

    let rva_to_off = |rva: u32| -> Option<usize> {
        for &(va, vs, rp, rs) in &sections {
            if rva >= va && rva < va.saturating_add(vs.max(rs)) {
                let delta = rva - va;
                if delta < rs {
                    return Some((rp + delta) as usize);
                }
            }
        }
        None
    };

    let clr_off = rva_to_off(clr_rva).ok_or("CLR header RVA unmapped")?;
    let meta_rva = read_u32_le(dll_bytes, clr_off + 8).ok_or("missing metadata RVA")?;
    let meta_off = rva_to_off(meta_rva).ok_or("metadata RVA unmapped")?;

    // BSJB metadata root
    if read_u32_le(dll_bytes, meta_off) != Some(0x424A_5342) {
        return Err("invalid CLR metadata root signature (expected BSJB)".into());
    }
    let ver_len = read_u32_le(dll_bytes, meta_off + 12).ok_or("missing metadata version len")? as usize;
    let mut cur = meta_off + 16 + ver_len;
    if cur % 4 != 0 {
        cur += 4 - (cur % 4);
    }
    cur += 2; // reserved flags
    let stream_count = read_u16_le(dll_bytes, cur).ok_or("missing stream count")? as usize;
    cur += 2;

    let mut tilde_slice: Option<&[u8]> = None;
    let mut strings_slice: Option<&[u8]> = None;

    for _ in 0..stream_count {
        let s_off = read_u32_le(dll_bytes, cur).ok_or("stream header offset EOF")? as usize;
        let s_size = read_u32_le(dll_bytes, cur + 4).ok_or("stream header size EOF")? as usize;
        cur += 8;
        let name_start = cur;
        while cur < dll_bytes.len() && dll_bytes[cur] != 0 {
            cur += 1;
        }
        let s_name = String::from_utf8_lossy(&dll_bytes[name_start..cur]).into_owned();
        cur += 1;
        if (cur - meta_off) % 4 != 0 {
            cur += 4 - ((cur - meta_off) % 4);
        }
        let abs_start = meta_off.checked_add(s_off).ok_or("stream offset overflow")?;
        let abs_end = abs_start.checked_add(s_size).ok_or("stream end overflow")?;
        if let Some(slice) = dll_bytes.get(abs_start..abs_end) {
            match s_name.as_str() {
                "#~" | "#-" => tilde_slice = Some(slice),
                "#Strings" => strings_slice = Some(slice),
                _ => {}
            }
        }
    }

    let tilde = tilde_slice.ok_or("missing #~ metadata table stream")?;
    let strings = strings_slice.unwrap_or(&[]);

    let read_str = |idx: u32| -> String {
        let start = idx as usize;
        if start >= strings.len() {
            return String::new();
        }
        let mut end = start;
        while end < strings.len() && strings[end] != 0 {
            end += 1;
        }
        String::from_utf8_lossy(&strings[start..end]).into_owned()
    };

    if tilde.len() < 24 {
        return Err("#~ stream too short".into());
    }
    let heap_sizes = tilde[6];
    let str_idx_size: usize = if (heap_sizes & 0x01) != 0 { 4 } else { 2 };
    let guid_idx_size: usize = if (heap_sizes & 0x02) != 0 { 4 } else { 2 };
    let blob_idx_size: usize = if (heap_sizes & 0x04) != 0 { 4 } else { 2 };

    let valid_mask = u64::from_le_bytes(tilde[8..16].try_into().unwrap());
    let mut tpos = 24usize;
    let mut row_counts = [0u32; 64];
    for table_id in 0..64 {
        if (valid_mask & (1u64 << table_id)) != 0 {
            row_counts[table_id] = read_u32_le(tilde, tpos).unwrap_or(0);
            tpos += 4;
        }
    }

    let simple_idx_size = |table: usize| -> usize {
        if row_counts[table] < 65536 { 2 } else { 4 }
    };
    let coded_idx_size = |tables: &[usize], tag_bits: u32| -> usize {
        let max_rows = tables.iter().map(|&t| row_counts[t]).max().unwrap_or(0);
        if max_rows < (1u32 << (16 - tag_bits)) { 2 } else { 4 }
    };

    let read_idx = |pos: &mut usize, sz: usize| -> u32 {
        let v = if sz == 4 {
            read_u32_le(tilde, *pos).unwrap_or(0)
        } else {
            read_u16_le(tilde, *pos).unwrap_or(0) as u32
        };
        *pos += sz;
        v
    };

    // Row sizes for tables 0..=6
    let module_row = 2 + str_idx_size + guid_idx_size * 3;
    let resolution_scope_sz = coded_idx_size(&[0x00, 0x1A, 0x23, 0x01], 2);
    let typeref_row = resolution_scope_sz + str_idx_size * 2;
    let typedef_or_ref_sz = coded_idx_size(&[0x02, 0x01, 0x1B], 2);
    let field_idx_sz = simple_idx_size(0x04);
    let method_idx_sz = simple_idx_size(0x06);

    // Table 0x00: Module
    tpos += (row_counts[0x00] as usize).saturating_mul(module_row);
    // Table 0x01: TypeRef
    tpos += (row_counts[0x01] as usize).saturating_mul(typeref_row);

    // Table 0x02: TypeDef
    struct RawTypeDef {
        flags: u32,
        name: String,
        namespace: String,
        field_list: u32,
        method_list: u32,
    }
    let typedef_count = row_counts[0x02] as usize;
    let mut raw_types = Vec::with_capacity(typedef_count.min(100_000));
    for _ in 0..typedef_count {
        if tpos + 4 + str_idx_size * 2 + typedef_or_ref_sz + field_idx_sz + method_idx_sz > tilde.len() {
            break;
        }
        let flags = read_u32_le(tilde, tpos).unwrap_or(0);
        tpos += 4;
        let name = read_str(read_idx(&mut tpos, str_idx_size));
        let namespace = read_str(read_idx(&mut tpos, str_idx_size));
        let _extends = read_idx(&mut tpos, typedef_or_ref_sz);
        let field_list = read_idx(&mut tpos, field_idx_sz);
        let method_list = read_idx(&mut tpos, method_idx_sz);
        raw_types.push(RawTypeDef {
            flags,
            name,
            namespace,
            field_list,
            method_list,
        });
    }

    // Table 0x03: FieldPtr (rare)
    tpos += (row_counts[0x03] as usize).saturating_mul(field_idx_sz);

    // Table 0x04: Field
    let field_count = row_counts[0x04] as usize;
    let mut fields = Vec::with_capacity(field_count.min(200_000));
    for _ in 0..field_count {
        if tpos + 2 + str_idx_size + blob_idx_size > tilde.len() {
            break;
        }
        tpos += 2; // flags
        let f_name = read_str(read_idx(&mut tpos, str_idx_size));
        let _sig = read_idx(&mut tpos, blob_idx_size);
        fields.push(f_name);
    }

    // Table 0x05: MethodPtr (rare)
    tpos += (row_counts[0x05] as usize).saturating_mul(method_idx_sz);

    // Table 0x06: MethodDef
    let method_count = row_counts[0x06] as usize;
    let param_idx_sz = simple_idx_size(0x08);
    let mut methods = Vec::with_capacity(method_count.min(200_000));
    for _ in 0..method_count {
        if tpos + 8 + str_idx_size + blob_idx_size + param_idx_sz > tilde.len() {
            break;
        }
        tpos += 8; // RVA (4) + ImplFlags (2) + Flags (2)
        let m_name = read_str(read_idx(&mut tpos, str_idx_size));
        let _sig = read_idx(&mut tpos, blob_idx_size);
        let _param_list = read_idx(&mut tpos, param_idx_sz);
        methods.push(m_name);
    }

    let mut types = Vec::new();
    for i in 0..raw_types.len() {
        let rt = &raw_types[i];
        if rt.name.is_empty()
            || rt.name == "<Module>"
            || rt.name.starts_with('<')
            || rt.name.contains("__AnonType")
        {
            continue;
        }

        let f_start = rt.field_list.saturating_sub(1) as usize;
        let f_end = raw_types
            .get(i + 1)
            .map(|n| n.field_list.saturating_sub(1) as usize)
            .unwrap_or(fields.len())
            .min(fields.len());
        let type_fields = if f_start < f_end {
            fields[f_start..f_end]
                .iter()
                .filter(|s| !s.is_empty() && !s.starts_with('<'))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let m_start = rt.method_list.saturating_sub(1) as usize;
        let m_end = raw_types
            .get(i + 1)
            .map(|n| n.method_list.saturating_sub(1) as usize)
            .unwrap_or(methods.len())
            .min(methods.len());
        let type_methods = if m_start < m_end {
            methods[m_start..m_end]
                .iter()
                .filter(|s| !s.is_empty() && !s.starts_with('<') && *s != ".ctor" && *s != ".cctor")
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let kind = if (rt.flags & 0x20) != 0 {
            "interface"
        } else {
            "class"
        };

        types.push(NetTypeStub {
            namespace: rt.namespace.clone(),
            name: rt.name.clone(),
            kind,
            fields: type_fields,
            methods: type_methods,
        });
    }

    Ok(NetAssemblyInfo {
        assembly_name: fallback_name.to_string(),
        types,
    })
}

/// Renders a clean, readable C# stub file for a recovered .NET type.
pub fn render_cs_stub(assembly_name: &str, ty: &NetTypeStub) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Recovered API stub from {assembly_name}");
    let _ = writeln!(out, "// Install 'ilspycmd' (dotnet tool install -g ilspycmd) to recover full method bodies.");
    let _ = writeln!(out, "using System;");
    let _ = writeln!(out, "using UnityEngine;");
    let _ = writeln!(out);

    let indent = if !ty.namespace.is_empty() {
        let _ = writeln!(out, "namespace {}", ty.namespace);
        let _ = writeln!(out, "{{");
        "    "
    } else {
        ""
    };

    let clean_name = sanitize_cs_ident(&ty.name);
    let _ = writeln!(out, "{indent}public {} {clean_name}", ty.kind);
    let _ = writeln!(out, "{indent}{{");

    for f in &ty.fields {
        let _ = writeln!(out, "{indent}    public object {};", sanitize_cs_ident(f));
    }
    if !ty.fields.is_empty() && !ty.methods.is_empty() {
        let _ = writeln!(out);
    }
    for m in &ty.methods {
        if ty.kind == "interface" {
            let _ = writeln!(out, "{indent}    void {}();", sanitize_cs_ident(m));
        } else {
            let _ = writeln!(out, "{indent}    public void {}()", sanitize_cs_ident(m));
            let _ = writeln!(out, "{indent}    {{");
            let _ = writeln!(out, "{indent}        // Method body requires ilspycmd decompilation");
            let _ = writeln!(out, "{indent}    }}");
            let _ = writeln!(out);
        }
    }

    let _ = writeln!(out, "{indent}}}");
    if !ty.namespace.is_empty() {
        let _ = writeln!(out, "}}");
    }
    out
}

fn sanitize_cs_ident(raw: &str) -> String {
    let head = raw.split('`').next().unwrap_or(raw);
    let s: String = head
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "Unknown".into() } else { s }
}
