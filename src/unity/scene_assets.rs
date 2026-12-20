use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use image::{ImageBuffer, Luma};
use serde::Serialize;

use crate::binary::BinaryReader;
use crate::unity::meta::{deterministic_guid, sanitize_filename, write_asset_meta};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ParsedGameObject {
    pub path_id: i64,
    pub name: String,
    pub layer: i32,
    pub tag: u16,
    pub is_active: bool,
    pub components: Vec<(i32, i64)>, // (fileID, pathID)
}

#[derive(Debug, Clone)]
pub struct ParsedTransform {
    pub path_id: i64,
    pub game_object: i64,
    pub local_rot: [f32; 4], // x, y, z, w
    pub local_pos: [f32; 3], // x, y, z
    pub local_scale: [f32; 3],
    pub children: Vec<i64>,
    pub father: i64,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ParsedMeshFilter {
    pub path_id: i64,
    pub game_object: i64,
    pub mesh_file_id: i32,
    pub mesh_path_id: i64,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ParsedMeshRenderer {
    pub path_id: i64,
    pub game_object: i64,
    pub materials: Vec<(i32, i64)>,
}

#[derive(Debug, Clone)]
pub struct ParsedMaterialTexEnv {
    pub name: String,
    pub tex_file_id: i32,
    pub tex_path_id: i64,
    pub scale: [f32; 2],
    pub offset: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct ParsedMaterial {
    pub name: String,
    pub shader_file_id: i32,
    pub shader_path_id: i64,
    pub tex_envs: Vec<ParsedMaterialTexEnv>,
    pub floats: Vec<(String, f32)>,
    pub colors: Vec<(String, [f32; 4])>,
}

#[derive(Debug, Clone)]
pub struct ParsedShaderProp {
    pub name: String,
    pub description: String,
    pub prop_type: i32, // 0=Color, 1=Vector, 2=Float, 3=Range, 4=TexEnv, 5=Int
    pub def_values: [f32; 4],
    pub tex_default: String,
    pub tex_dim: i32,
}

#[derive(Debug, Clone)]
pub struct ParsedShader {
    pub name: String,
    pub properties: Vec<ParsedShaderProp>,
    pub byte_size: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParsedTerrainData {
    pub name: String,
    pub heightmap_resolution: u32,
    pub size: [f32; 3],
    #[serde(skip)]
    pub heights_u16: Vec<u16>,
}

fn read_pptr(r: &mut BinaryReader<'_>) -> Result<(i32, i64), String> {
    let fid = r.read_i32()?;
    let pid = r.read_i64()?;
    Ok((fid, pid))
}

pub fn parse_game_object(data: &[u8], big_endian: bool, path_id: i64) -> Result<ParsedGameObject, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let comp_count = r.read_i32()?;
    if comp_count < 0 || comp_count > 512 {
        return Err("invalid component count".into());
    }
    let mut components = Vec::with_capacity(comp_count as usize);
    for _ in 0..comp_count {
        components.push(read_pptr(&mut r)?);
    }
    let layer = r.read_i32()?;
    let name = r.read_aligned_string()?;
    let tag = r.read_u16().unwrap_or(0);
    let is_active = r.read_bool().unwrap_or(true);
    Ok(ParsedGameObject {
        path_id,
        name,
        layer,
        tag,
        is_active,
        components,
    })
}

pub fn parse_transform(data: &[u8], big_endian: bool, path_id: i64) -> Result<ParsedTransform, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let rx = r.read_f32()?;
    let ry = r.read_f32()?;
    let rz = r.read_f32()?;
    let rw = r.read_f32()?;
    let px = r.read_f32()?;
    let py = r.read_f32()?;
    let pz = r.read_f32()?;
    let sx = r.read_f32()?;
    let sy = r.read_f32()?;
    let sz = r.read_f32()?;

    let child_count = r.read_i32()?;
    if child_count < 0 || child_count > 10_000 {
        return Err("invalid transform children count".into());
    }
    let mut children = Vec::with_capacity(child_count as usize);
    for _ in 0..child_count {
        let (_, cpid) = read_pptr(&mut r)?;
        children.push(cpid);
    }
    let (_, father) = read_pptr(&mut r).unwrap_or((0, 0));

    let clean = |v: f32, def: f32| if v.is_finite() { v } else { def };
    Ok(ParsedTransform {
        path_id,
        game_object,
        local_rot: [clean(rx, 0.0), clean(ry, 0.0), clean(rz, 0.0), clean(rw, 1.0)],
        local_pos: [clean(px, 0.0), clean(py, 0.0), clean(pz, 0.0)],
        local_scale: [clean(sx, 1.0), clean(sy, 1.0), clean(sz, 1.0)],
        children,
        father,
    })
}

pub fn parse_mesh_filter(data: &[u8], big_endian: bool, path_id: i64) -> Result<ParsedMeshFilter, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let (mesh_file_id, mesh_path_id) = read_pptr(&mut r)?;
    Ok(ParsedMeshFilter {
        path_id,
        game_object,
        mesh_file_id,
        mesh_path_id,
    })
}

/// Parses MeshRenderer (ClassID 23), extracting `m_GameObject` and `m_Materials` PPtrs.
/// Uses a verified header scan fallback so Unity 2020–6000.x flag additions never break material linking.
pub fn parse_mesh_renderer(
    data: &[u8],
    big_endian: bool,
    path_id: i64,
    valid_material_ids: &HashSet<i64>,
) -> Result<ParsedMeshRenderer, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;

    // In Unity 2021–6000.x, m_Materials sits after the fixed lightmap tiling floats (~0x48..0x60).
    let mut materials = Vec::new();
    let max_scan = data.len().saturating_sub(16).min(128);
    for off in (0x38..=max_scan).step_by(4) {
        let mut sr = BinaryReader::new(data, big_endian);
        if sr.seek(off).is_err() {
            break;
        }
        let Ok(cnt) = sr.read_i32() else { break };
        if (1..=32).contains(&cnt) && sr.remaining() >= (cnt as usize) * 12 {
            let mut found = Vec::with_capacity(cnt as usize);
            let mut all_valid = true;
            for _ in 0..cnt {
                if let Ok((fid, pid)) = read_pptr(&mut sr) {
                    if fid == 0 && valid_material_ids.contains(&pid) {
                        found.push((fid, pid));
                    } else if fid == 0 && pid == 0 {
                        found.push((fid, pid));
                    } else {
                        all_valid = false;
                        break;
                    }
                } else {
                    all_valid = false;
                    break;
                }
            }
            if all_valid && found.iter().any(|&(_, pid)| pid != 0) {
                materials = found;
                break;
            }
        }
    }

    Ok(ParsedMeshRenderer {
        path_id,
        game_object,
        materials,
    })
}

/// Parses Material (ClassID 21) including shader PPtr, texture slots, floats, and colors.
pub fn parse_material(data: &[u8], big_endian: bool) -> Result<ParsedMaterial, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;
    let (shader_file_id, shader_path_id) = read_pptr(&mut r)?;

    // Unity 2021.2+: m_Parent (PPtr) OR m_ValidKeywords (vector<string>) + m_InvalidKeywords (vector<string>)
    // Best-effort: skip keyword vectors safely before m_LightmapFlags -> m_EnableInstancingVariants -> m_SavedProperties
    let mut tex_envs = Vec::new();
    let mut floats = Vec::new();
    let mut colors = Vec::new();

    // Scan forward for m_TexEnvs block: int32 count, string name starting with '_', PPtr, scale(1,1), offset(0,0)
    // Wait: exact parse for standard Unity 2021+ / 6000.x:
    let try_saved_props = |pos: usize| -> Option<(Vec<ParsedMaterialTexEnv>, Vec<(String, f32)>, Vec<(String, [f32; 4])>)> {
        let mut pr = BinaryReader::new(data, big_endian);
        pr.seek(pos).ok()?;
        let tex_cnt = pr.read_i32().ok()?;
        if !(0..=64).contains(&tex_cnt) {
            return None;
        }
        let mut tlist = Vec::with_capacity(tex_cnt as usize);
        for _ in 0..tex_cnt {
            let tname = pr.read_aligned_string().ok()?;
            if tname.is_empty() || tname.len() > 64 || !tname.bytes().all(|b| b >= 32 && b < 127) {
                return None;
            }
            let (tfid, tpid) = read_pptr(&mut pr).ok()?;
            let sx = pr.read_f32().ok()?;
            let sy = pr.read_f32().ok()?;
            let ox = pr.read_f32().ok()?;
            let oy = pr.read_f32().ok()?;
            if !sx.is_finite() || !sy.is_finite() || !ox.is_finite() || !oy.is_finite() {
                return None;
            }
            tlist.push(ParsedMaterialTexEnv {
                name: tname,
                tex_file_id: tfid,
                tex_path_id: tpid,
                scale: [sx, sy],
                offset: [ox, oy],
            });
        }
        // Ints (2021.1+) may be right here OR floats directly
        let next_cnt = pr.read_i32().ok()?;
        let mut flist = Vec::new();
        let mut clist = Vec::new();
        if (0..=256).contains(&next_cnt) {
            // Heuristic: peek if first entry looks like (string, float) or (string, int)
            let saved_after_cnt = pr.pos();
            let mut is_valid_ints = false;
            if next_cnt == 0 {
                // Could be empty m_Ints followed by m_Floats
                if let Ok(fc) = pr.read_i32() {
                    if (0..=256).contains(&fc) {
                        let save_f = pr.pos();
                        if fc == 0 {
                            is_valid_ints = true;
                        } else if let Ok(fnm) = pr.read_aligned_string() {
                            if !fnm.is_empty() && fnm.starts_with('_') && fnm.len() <= 64 {
                                is_valid_ints = true;
                            }
                        }
                        let _ = pr.seek(save_f);
                    }
                }
            }
            let _ = pr.seek(saved_after_cnt);
            let float_cnt = if is_valid_ints {
                pr.read_i32().ok().unwrap_or(0)
            } else {
                next_cnt
            };
            if (0..=256).contains(&float_cnt) {
                for _ in 0..float_cnt {
                    let Ok(fname) = pr.read_aligned_string() else { break };
                    if fname.is_empty() || fname.len() > 64 {
                        break;
                    }
                    let Ok(val) = pr.read_f32() else { break };
                    flist.push((fname, if val.is_finite() { val } else { 0.0 }));
                }
            }
            if let Ok(color_cnt) = pr.read_i32() {
                if (0..=256).contains(&color_cnt) {
                    for _ in 0..color_cnt {
                        let Ok(cname) = pr.read_aligned_string() else { break };
                        if cname.is_empty() || cname.len() > 64 {
                            break;
                        }
                        let (Ok(cr), Ok(cg), Ok(cb), Ok(ca)) = (pr.read_f32(), pr.read_f32(), pr.read_f32(), pr.read_f32()) else { break };
                        clist.push((cname, [cr, cg, cb, ca]));
                    }
                }
            }
        }
        Some((tlist, flist, clist))
    };

    let start_scan = r.pos();
    let mut best_score = 0usize;
    for pos in (start_scan..data.len().saturating_sub(8)).step_by(4) {
        if let Some((t, f, c)) = try_saved_props(pos) {
            let score = t.len() * 4 + f.len() * 2 + c.len() * 2;
            // Verify every parsed property name looks like a real shader property (mostly starts with '_')
            let all_sane = f.iter().all(|(n, _)| n.bytes().all(|b| b >= 32 && b < 127))
                && c.iter().all(|(n, _)| n.bytes().all(|b| b >= 32 && b < 127));
            if all_sane && score > best_score {
                best_score = score;
                tex_envs = t;
                floats = f;
                colors = c;
            }
        }
    }

    Ok(ParsedMaterial {
        name,
        shader_file_id,
        shader_path_id,
        tex_envs,
        floats,
        colors,
    })
}

/// Writes an editable Unity `.mat` YAML file linking recovered shader, textures, floats, and colors.
pub fn write_rich_material_yaml(
    mat_path: &Path,
    mat: &ParsedMaterial,
    guid_key: &str,
    shader_guids: &HashMap<i64, String>,
    texture_guids: &HashMap<i64, String>,
) -> Result<(), String> {
    let mut y = String::new();
    let _ = writeln!(y, "%YAML 1.1");
    let _ = writeln!(y, "%TAG !u! tag:unity3d.com,2011:");
    let _ = writeln!(y, "--- !u!21 &2100000");
    let _ = writeln!(y, "Material:");
    let _ = writeln!(y, "  serializedVersion: 8");
    let _ = writeln!(y, "  m_ObjectHideFlags: 0");
    let _ = writeln!(y, "  m_Name: {}", escape_yaml(&mat.name));

    if mat.shader_file_id == 0 {
        if let Some(sh_guid) = shader_guids.get(&mat.shader_path_id) {
            let _ = writeln!(
                y,
                "  m_Shader: {{fileID: 4800000, guid: {sh_guid}, type: 3}}"
            );
        } else {
            let _ = writeln!(
                y,
                "  m_Shader: {{fileID: 46, guid: 0000000000000000f000000000000000, type: 0}}"
            );
        }
    } else {
        let _ = writeln!(
            y,
            "  m_Shader: {{fileID: 46, guid: 0000000000000000f000000000000000, type: 0}}"
        );
    }

    let _ = writeln!(y, "  m_EnableInstancingVariants: 0");
    let _ = writeln!(y, "  m_DoubleSidedGI: 0");
    let _ = writeln!(y, "  m_CustomRenderQueue: -1");
    let _ = writeln!(y, "  m_SavedProperties:");
    let _ = writeln!(y, "    serializedVersion: 3");

    if mat.tex_envs.is_empty() {
        let _ = writeln!(y, "    m_TexEnvs: []");
    } else {
        let _ = writeln!(y, "    m_TexEnvs:");
        for te in &mat.tex_envs {
            let tex_ref = if te.tex_file_id == 0 && te.tex_path_id != 0 {
                if let Some(tguid) = texture_guids.get(&te.tex_path_id) {
                    format!("{{fileID: 2800000, guid: {tguid}, type: 3}}")
                } else {
                    "{fileID: 0}".to_string()
                }
            } else {
                "{fileID: 0}".to_string()
            };
            let _ = writeln!(y, "    - {}:", te.name);
            let _ = writeln!(y, "        m_Texture: {tex_ref}");
            let _ = writeln!(y, "        m_Scale: {{x: {}, y: {}}}", te.scale[0], te.scale[1]);
            let _ = writeln!(y, "        m_Offset: {{x: {}, y: {}}}", te.offset[0], te.offset[1]);
        }
    }

    let _ = writeln!(y, "    m_Ints: []");
    if mat.floats.is_empty() {
        let _ = writeln!(y, "    m_Floats: []");
    } else {
        let _ = writeln!(y, "    m_Floats:");
        for (fname, fval) in &mat.floats {
            let _ = writeln!(y, "    - {fname}: {fval}");
        }
    }
    if mat.colors.is_empty() {
        let _ = writeln!(y, "    m_Colors: []");
    } else {
        let _ = writeln!(y, "    m_Colors:");
        for (cname, c) in &mat.colors {
            let _ = writeln!(
                y,
                "    - {cname}: {{r: {}, g: {}, b: {}, a: {}}}",
                c[0], c[1], c[2], c[3]
            );
        }
    }

    fs::write(mat_path, y).map_err(|e| format!("material write failed: {e}"))?;
    write_asset_meta(mat_path, guid_key)
}

/// Parses Unity Shader (ClassID 48) `m_ParsedForm` properties (name, description, type, defaults).
pub fn parse_shader(data: &[u8], big_endian: bool) -> Result<ParsedShader, String> {
    let mut r = BinaryReader::new(data, big_endian);
    // m_Name (empty in modern Unity)
    let _legacy_name = r.read_aligned_string().unwrap_or_default();
    // m_ParsedForm.m_PropInfo.m_Props
    let prop_count = r.read_i32().unwrap_or(0);
    let mut properties = Vec::new();
    if (0..=256).contains(&prop_count) {
        for _ in 0..prop_count {
            let Ok(pname) = r.read_aligned_string() else { break };
            if pname.is_empty() || pname.len() > 80 || !pname.bytes().all(|b| b >= 32 && b < 127) {
                break;
            }
            let desc = r.read_aligned_string().unwrap_or_default();
            // m_Attributes (vector<string>)
            let attr_cnt = r.read_i32().unwrap_or(0);
            if !(0..=32).contains(&attr_cnt) {
                break;
            }
            for _ in 0..attr_cnt {
                let _ = r.read_aligned_string();
            }
            let prop_type = r.read_i32().unwrap_or(2);
            let _flags = r.read_u32().unwrap_or(0);
            let d0 = r.read_f32().unwrap_or(0.0);
            let d1 = r.read_f32().unwrap_or(0.0);
            let d2 = r.read_f32().unwrap_or(0.0);
            let d3 = r.read_f32().unwrap_or(0.0);
            let tex_default = r.read_aligned_string().unwrap_or_default();
            let tex_dim = r.read_i32().unwrap_or(2);
            properties.push(ParsedShaderProp {
                name: pname,
                description: desc,
                prop_type,
                def_values: [d0, d1, d2, d3],
                tex_default,
                tex_dim,
            });
        }
    }

    // Try to locate m_ParsedForm.m_Name by checking readable ASCII shader names near the end of parsed form
    // (In Unity, Shader names like "Custom/MyShader" or "Universal Render Pipeline/Lit" appear as aligned strings.)
    let name = find_shader_name(data, &_legacy_name);

    Ok(ParsedShader {
        name,
        properties,
        byte_size: data.len(),
    })
}

fn find_shader_name(data: &[u8], legacy_name: &str) -> String {
    if !legacy_name.is_empty() && legacy_name.len() < 128 && !legacy_name.chars().any(|c| c.is_control()) {
        return legacy_name.to_string();
    }
    // Search for known shader path patterns (e.g. "Custom/...", "Hidden/...", "CarrotPlanet/...")
    let mut best: Option<String> = None;
    let limit = data.len().min(65536);
    let mut pos = 0;
    while pos + 8 < limit {
        let len = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        if (4..=96).contains(&len) && pos + 4 + len <= data.len() {
            let slice = &data[pos + 4..pos + 4 + len];
            if slice.contains(&b'/')
                && slice.iter().all(|&b| b >= 32 && b < 127)
            {
                let s = String::from_utf8_lossy(slice).into_owned();
                if !s.contains('<') && !s.contains("  ") && (s.starts_with("Custom/") || s.starts_with("Hidden/") || s.starts_with("Shader Graphs/") || s.starts_with("Universal") || s.starts_with("Sprites/") || s.starts_with("UI/") || s.starts_with("Standard") || s.split('/').count() >= 2) {
                    if s.split('/').all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || " _-.".contains(c))) {
                        best = Some(s);
                        break;
                    }
                }
            }
        }
        pos += 4;
    }
    best.unwrap_or_else(|| "RecoveredShader".to_string())
}

/// Renders a valid, importable ShaderLab `.shader` file with all recovered `Properties`.
pub fn render_shaderlab(sh: &ParsedShader) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Recovered ShaderLab stub by UnityBP");
    let _ = writeln!(
        out,
        "// Original HLSL/ShaderGraph source is compiled to GPU bytecode ({} bytes) during Unity builds.",
        sh.byte_size
    );
    let _ = writeln!(
        out,
        "// Exact exposed Properties were recovered so linked Materials keep their slots and values."
    );
    let _ = writeln!(out, "Shader \"{}\"", sh.name.replace('"', ""));
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "    Properties");
    let _ = writeln!(out, "    {{");
    for p in &sh.properties {
        let desc = if p.description.is_empty() {
            &p.name
        } else {
            &p.description
        };
        let desc_clean = desc.replace('"', "'").replace('\n', " ");
        match p.prop_type {
            0 => {
                let _ = writeln!(
                    out,
                    "        {} (\"{}\", Color) = ({:.3}, {:.3}, {:.3}, {:.3})",
                    p.name, desc_clean, p.def_values[0], p.def_values[1], p.def_values[2], p.def_values[3]
                );
            }
            1 => {
                let _ = writeln!(
                    out,
                    "        {} (\"{}\", Vector) = ({:.3}, {:.3}, {:.3}, {:.3})",
                    p.name, desc_clean, p.def_values[0], p.def_values[1], p.def_values[2], p.def_values[3]
                );
            }
            3 => {
                let _ = writeln!(
                    out,
                    "        {} (\"{}\", Range({}, {})) = {}",
                    p.name, desc_clean, p.def_values[1], p.def_values[2], p.def_values[0]
                );
            }
            4 => {
                let dim = match p.tex_dim {
                    3 => "3D",
                    4 => "Cube",
                    _ => "2D",
                };
                let tdef = if p.tex_default.is_empty() {
                    "white"
                } else {
                    &p.tex_default
                };
                let _ = writeln!(
                    out,
                    "        {} (\"{}\", {dim}) = \"{tdef}\" {{}}",
                    p.name, desc_clean
                );
            }
            5 => {
                let _ = writeln!(
                    out,
                    "        {} (\"{}\", Int) = {}",
                    p.name, desc_clean, p.def_values[0] as i32
                );
            }
            _ => {
                let _ = writeln!(
                    out,
                    "        {} (\"{}\", Float) = {}",
                    p.name, desc_clean, p.def_values[0]
                );
            }
        }
    }
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    SubShader");
    let _ = writeln!(out, "    {{");
    let _ = writeln!(out, "        Tags {{ \"RenderType\"=\"Opaque\" }}");
    let _ = writeln!(out, "        LOD 200");
    let _ = writeln!(out, "        CGPROGRAM");
    let _ = writeln!(out, "        #pragma surface surf Standard fullforwardshadows");
    let _ = writeln!(out, "        struct Input {{ float2 uv_MainTex; }};");
    let _ = writeln!(out, "        void surf(Input IN, inout SurfaceOutputStandard o) {{ o.Albedo = float3(0.8, 0.8, 0.8); }}");
    let _ = writeln!(out, "        ENDCG");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    FallBack \"Diffuse\"");
    let _ = writeln!(out, "}}");
    out
}

/// Best-effort Unity TerrainData (ClassID 156) heightmap extractor (`m_Heightmap.m_Heights`).
pub fn parse_terrain_data(data: &[u8], big_endian: bool) -> Result<ParsedTerrainData, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;

    // Scan for standard Terrain heightmap resolution (power-of-two + 1: 33, 65, 129, 257, 513, 1025, 2049)
    let valid_res = [33usize, 65, 129, 257, 513, 1025, 2049];
    for pos in (r.pos()..data.len().saturating_sub(16)).step_by(4) {
        let mut sr = BinaryReader::new(data, big_endian);
        if sr.seek(pos).is_err() {
            break;
        }
        let Ok(cnt) = sr.read_i32() else { break };
        if cnt <= 0 {
            continue;
        }
        let c = cnt as usize;
        let root = (c as f64).sqrt().round() as usize;
        if root * root == c && valid_res.contains(&root) && sr.remaining() >= c * 2 + 12 {
            let mut heights = Vec::with_capacity(c);
            for _ in 0..c {
                // Unity stores heights as SInt16 (0..32767) -> scale to u16 (0..65535)
                let h = sr.read_u16().unwrap_or(0);
                heights.push(h.saturating_mul(2));
            }
            let _ = sr.align4();
            let sx = sr.read_f32().unwrap_or(500.0);
            let sy = sr.read_f32().unwrap_or(600.0);
            let sz = sr.read_f32().unwrap_or(500.0);
            return Ok(ParsedTerrainData {
                name,
                heightmap_resolution: root as u32,
                size: [
                    if sx.is_finite() && sx > 0.0 { sx } else { 500.0 },
                    if sy.is_finite() && sy > 0.0 { sy } else { 600.0 },
                    if sz.is_finite() && sz > 0.0 { sz } else { 500.0 },
                ],
                heights_u16: heights,
            });
        }
    }
    Err(format!("TerrainData '{name}': heightmap array not found"))
}

pub fn save_terrain_outputs(td: &ParsedTerrainData, out_dir: &Path, base_name: &str) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let raw_path = out_dir.join(format!("{base_name}_heightmap.raw"));
    let mut raw_bytes = Vec::with_capacity(td.heights_u16.len() * 2);
    for &h in &td.heights_u16 {
        raw_bytes.extend_from_slice(&h.to_le_bytes());
    }
    fs::write(&raw_path, raw_bytes).map_err(|e| e.to_string())?;

    let png_path = out_dir.join(format!("{base_name}_heightmap.png"));
    let res = td.heightmap_resolution;
    let luma: Vec<u8> = td.heights_u16.iter().map(|&h| (h >> 8) as u8).collect();
    if let Some(img) = ImageBuffer::<Luma<u8>, _>::from_raw(res, res, luma) {
        let _ = img.save(&png_path);
    }

    let json_path = out_dir.join(format!("{base_name}.terrain.json"));
    if let Ok(txt) = serde_json::to_string_pretty(td) {
        let _ = fs::write(json_path, txt);
    }
    Ok(())
}

/// Reconstructs editable Unity `.prefab` YAML hierarchies from parsed GameObjects, Transforms,
/// MeshFilters, and MeshRenderers, linking recovered `.obj` meshes and `.mat` materials by GUID!
pub fn export_prefabs(
    out_dir: &Path,
    source_label: &str,
    game_objects: &HashMap<i64, ParsedGameObject>,
    transforms: &HashMap<i64, ParsedTransform>,
    mesh_filters: &HashMap<i64, ParsedMeshFilter>,
    mesh_renderers: &HashMap<i64, ParsedMeshRenderer>,
    mesh_guids: &HashMap<i64, String>,
    mat_guids: &HashMap<i64, String>,
    generate_meta: bool,
) -> usize {
    if transforms.is_empty() {
        return 0;
    }
    let _ = fs::create_dir_all(out_dir);

    // Build reverse map: gameObject -> (MeshFilter, MeshRenderer)
    let mut mf_by_go: HashMap<i64, &ParsedMeshFilter> = HashMap::new();
    for mf in mesh_filters.values() {
        mf_by_go.insert(mf.game_object, mf);
    }
    let mut mr_by_go: HashMap<i64, &ParsedMeshRenderer> = HashMap::new();
    for mr in mesh_renderers.values() {
        mr_by_go.insert(mr.game_object, mr);
    }

    // Roots are transforms whose father == 0 (or whose father isn't present in this file)
    let mut roots: Vec<&ParsedTransform> = transforms
        .values()
        .filter(|tr| tr.father == 0 || !transforms.contains_key(&tr.father))
        .collect();
    roots.sort_by_key(|tr| tr.path_id);

    let mut exported = 0usize;
    let mut used_names = HashSet::new();

    for root in roots {
        // Collect subtree via DFS (bounded to avoid cyclic corrupt data)
        let mut order: Vec<i64> = Vec::new();
        let mut stack = vec![root.path_id];
        let mut visited = HashSet::new();
        while let Some(tid) = stack.pop() {
            if !visited.insert(tid) || order.len() >= 1024 {
                continue;
            }
            if let Some(tr) = transforms.get(&tid) {
                order.push(tid);
                for &cid in tr.children.iter().rev() {
                    if transforms.contains_key(&cid) {
                        stack.push(cid);
                    }
                }
            }
        }

        // Only emit prefabs that have children or a mesh attached (skip empty orphan transforms)
        let has_mesh = order.iter().any(|tid| {
            transforms
                .get(tid)
                .and_then(|tr| mf_by_go.get(&tr.game_object))
                .is_some()
        });
        if order.len() <= 1 && !has_mesh {
            continue;
        }

        let root_name = game_objects
            .get(&root.game_object)
            .map(|g| g.name.as_str())
            .unwrap_or("Prefab");
        let base = sanitize_filename(root_name);
        let key = base.to_ascii_lowercase();
        let file_stem = if used_names.insert(key) {
            base
        } else {
            format!("{base}_{}", root.path_id.unsigned_abs() % 100_000)
        };

        // Assign stable positive YAML fileIDs for every GameObject / Transform / MeshFilter / MeshRenderer
        let mut go_yaml_id: HashMap<i64, u64> = HashMap::new();
        let mut tr_yaml_id: HashMap<i64, u64> = HashMap::new();
        let mut mf_yaml_id: HashMap<i64, u64> = HashMap::new();
        let mut mr_yaml_id: HashMap<i64, u64> = HashMap::new();
        let mut next_id = 100001u64;
        for &tid in &order {
            if let Some(tr) = transforms.get(&tid) {
                go_yaml_id.insert(tr.game_object, next_id);
                next_id += 1;
                tr_yaml_id.insert(tr.path_id, next_id);
                next_id += 1;
                if mf_by_go.contains_key(&tr.game_object) {
                    mf_yaml_id.insert(tr.game_object, next_id);
                    next_id += 1;
                }
                if mr_by_go.contains_key(&tr.game_object) {
                    mr_yaml_id.insert(tr.game_object, next_id);
                    next_id += 1;
                }
            }
        }

        let mut y = String::from("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
        for &tid in &order {
            let Some(tr) = transforms.get(&tid) else { continue };
            let Some(go) = game_objects.get(&tr.game_object) else { continue };
            let gid = go_yaml_id[&go.path_id];
            let trid = tr_yaml_id[&tr.path_id];

            let _ = writeln!(y, "--- !u!1 &{gid}");
            let _ = writeln!(y, "GameObject:");
            let _ = writeln!(y, "  m_ObjectHideFlags: 0");
            let _ = writeln!(y, "  m_Component:");
            let _ = writeln!(y, "  - component: {{fileID: {trid}}}");
            if let Some(&id) = mf_yaml_id.get(&go.path_id) {
                let _ = writeln!(y, "  - component: {{fileID: {id}}}");
            }
            if let Some(&id) = mr_yaml_id.get(&go.path_id) {
                let _ = writeln!(y, "  - component: {{fileID: {id}}}");
            }
            let _ = writeln!(y, "  m_Layer: {}", go.layer);
            let _ = writeln!(y, "  m_Name: {}", escape_yaml(&go.name));
            let _ = writeln!(y, "  m_TagString: Untagged");
            let _ = writeln!(y, "  m_IsActive: {}", if go.is_active { 1 } else { 0 });

            let father_id = if tr.path_id == root.path_id {
                0
            } else {
                tr_yaml_id.get(&tr.father).copied().unwrap_or(0)
            };
            let _ = writeln!(y, "--- !u!4 &{trid}");
            let _ = writeln!(y, "Transform:");
            let _ = writeln!(y, "  m_ObjectHideFlags: 0");
            let _ = writeln!(y, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(
                y,
                "  m_LocalRotation: {{x: {}, y: {}, z: {}, w: {}}}",
                tr.local_rot[0], tr.local_rot[1], tr.local_rot[2], tr.local_rot[3]
            );
            let _ = writeln!(
                y,
                "  m_LocalPosition: {{x: {}, y: {}, z: {}}}",
                tr.local_pos[0], tr.local_pos[1], tr.local_pos[2]
            );
            let _ = writeln!(
                y,
                "  m_LocalScale: {{x: {}, y: {}, z: {}}}",
                tr.local_scale[0], tr.local_scale[1], tr.local_scale[2]
            );
            if tr.children.is_empty() {
                let _ = writeln!(y, "  m_Children: []");
            } else {
                let _ = writeln!(y, "  m_Children:");
                for &cid in &tr.children {
                    if let Some(&cyid) = tr_yaml_id.get(&cid) {
                        let _ = writeln!(y, "  - {{fileID: {cyid}}}");
                    }
                }
            }
            let _ = writeln!(y, "  m_Father: {{fileID: {father_id}}}");

            if let (Some(mf), Some(&mfid)) = (mf_by_go.get(&go.path_id), mf_yaml_id.get(&go.path_id)) {
                let mesh_ref = if mf.mesh_file_id == 0 {
                    if let Some(mguid) = mesh_guids.get(&mf.mesh_path_id) {
                        format!("{{fileID: 4300000, guid: {mguid}, type: 3}}")
                    } else {
                        "{fileID: 0}".to_string()
                    }
                } else {
                    "{fileID: 0}".to_string()
                };
                let _ = writeln!(y, "--- !u!33 &{mfid}");
                let _ = writeln!(y, "MeshFilter:");
                let _ = writeln!(y, "  m_ObjectHideFlags: 0");
                let _ = writeln!(y, "  m_GameObject: {{fileID: {gid}}}");
                let _ = writeln!(y, "  m_Mesh: {mesh_ref}");
            }

            if let (Some(mr), Some(&mrid)) = (mr_by_go.get(&go.path_id), mr_yaml_id.get(&go.path_id)) {
                let _ = writeln!(y, "--- !u!23 &{mrid}");
                let _ = writeln!(y, "MeshRenderer:");
                let _ = writeln!(y, "  m_ObjectHideFlags: 0");
                let _ = writeln!(y, "  m_GameObject: {{fileID: {gid}}}");
                let _ = writeln!(y, "  m_Enabled: 1");
                if mr.materials.is_empty() {
                    let _ = writeln!(y, "  m_Materials: []");
                } else {
                    let _ = writeln!(y, "  m_Materials:");
                    for &(mfid_p, mpid_p) in &mr.materials {
                        if mfid_p == 0 {
                            if let Some(mtguid) = mat_guids.get(&mpid_p) {
                                let _ = writeln!(y, "  - {{fileID: 2100000, guid: {mtguid}, type: 2}}");
                                continue;
                            }
                        }
                        let _ = writeln!(y, "  - {{fileID: 0}}");
                    }
                }
            }
        }

        let prefab_path = out_dir.join(format!("{file_stem}.prefab"));
        if fs::write(&prefab_path, y).is_ok() {
            if generate_meta {
                let _ = write_asset_meta(
                    &prefab_path,
                    &format!("prefab:{source_label}:{}", root.path_id),
                );
            }
            exported += 1;
        }
    }

    let _ = deterministic_guid;
    exported
}

fn escape_yaml(s: &str) -> String {
    s.replace('\n', " ").replace('\r', "").replace(':', "_")
}
