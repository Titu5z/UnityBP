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
#[allow(dead_code)]
pub struct ParsedSkinnedMeshRenderer {
    pub path_id: i64,
    pub game_object: i64,
    pub materials: Vec<(i32, i64)>,
    pub mesh_file_id: i32,
    pub mesh_path_id: i64,
}

#[derive(Debug, Clone)]
pub struct ParsedBoxCollider {
    pub game_object: i64,
    pub enabled: bool,
    pub is_trigger: bool,
    pub size: [f32; 3],
    pub center: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct ParsedSphereCollider {
    pub game_object: i64,
    pub enabled: bool,
    pub is_trigger: bool,
    pub radius: f32,
    pub center: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct ParsedCapsuleCollider {
    pub game_object: i64,
    pub enabled: bool,
    pub is_trigger: bool,
    pub radius: f32,
    pub height: f32,
    pub direction: i32,
    pub center: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct ParsedMeshCollider {
    pub game_object: i64,
    pub enabled: bool,
    pub is_trigger: bool,
    pub convex: bool,
    pub mesh_file_id: i32,
    pub mesh_path_id: i64,
}

#[derive(Debug, Clone)]
pub struct ParsedRigidbody {
    pub game_object: i64,
    pub mass: f32,
    pub drag: f32,
    pub angular_drag: f32,
    pub use_gravity: bool,
    pub is_kinematic: bool,
}

#[derive(Debug, Clone)]
pub struct ParsedLight {
    pub game_object: i64,
    pub enabled: bool,
    pub light_type: i32,
    pub color: [f32; 4],
    pub intensity: f32,
    pub range: f32,
    pub spot_angle: f32,
}

#[derive(Debug, Clone)]
pub struct ParsedCamera {
    pub game_object: i64,
    pub enabled: bool,
    pub clear_flags: u32,
    pub bg_color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct ParsedAudioSource {
    pub game_object: i64,
    pub enabled: bool,
    pub clip_file_id: i32,
    pub clip_path_id: i64,
}

#[derive(Debug, Clone)]
pub struct ParsedAnimator {
    pub game_object: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ParsedMonoBehaviour {
    pub path_id: i64,
    pub game_object: i64,
    pub enabled: bool,
    pub script_file_id: i32,
    pub script_path_id: i64,
    pub name: String,
}

#[derive(Debug, Default)]
pub struct ComponentStore {
    pub box_colliders: Vec<ParsedBoxCollider>,
    pub sphere_colliders: Vec<ParsedSphereCollider>,
    pub capsule_colliders: Vec<ParsedCapsuleCollider>,
    pub mesh_colliders: Vec<ParsedMeshCollider>,
    pub rigidbodies: Vec<ParsedRigidbody>,
    pub lights: Vec<ParsedLight>,
    pub cameras: Vec<ParsedCamera>,
    pub audio_sources: Vec<ParsedAudioSource>,
    pub animators: Vec<ParsedAnimator>,
    pub skinned_mesh_renderers: Vec<ParsedSkinnedMeshRenderer>,
    pub mono_behaviours: Vec<ParsedMonoBehaviour>,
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
    // Penalize compiler pass names such as ".../SHADOWCASTER" so the real shader name wins!
    let mut best: Option<(i32, String)> = None;
    let limit = data.len().min(65536);
    let mut pos = 0;
    while pos + 8 < limit {
        let len = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        if (4..=96).contains(&len) && pos + 4 + len <= data.len() {
            let slice = &data[pos + 4..pos + 4 + len];
            if slice.contains(&b'/') && slice.iter().all(|&b| b >= 32 && b < 127) {
                let s = String::from_utf8_lossy(slice).into_owned();
                if !s.contains('<')
                    && !s.contains("  ")
                    && (s.starts_with("Custom/")
                        || s.starts_with("Hidden/")
                        || s.starts_with("Shader Graphs/")
                        || s.starts_with("Universal")
                        || s.starts_with("Sprites/")
                        || s.starts_with("UI/")
                        || s.starts_with("Standard")
                        || s.split('/').count() >= 2)
                    && s.split('/').all(|seg| {
                        !seg.is_empty()
                            && seg
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || " _-.".contains(c))
                    })
                {
                    let segs: Vec<&str> = s.split('/').collect();
                    let last = segs.last().copied().unwrap_or("");
                    let last_upper = last.to_ascii_uppercase();
                    let looks_like_pass = matches!(
                        last_upper.as_str(),
                        "SHADOWCASTER"
                            | "DEPTHONLY"
                            | "DEPTHNORMALS"
                            | "DEPTHNORMALSONLY"
                            | "UNIVERSALFORWARD"
                            | "UNIVERSALFORWARDONLY"
                            | "FORWARD"
                            | "FORWARDBASE"
                            | "FORWARDADD"
                            | "GBUFFER"
                            | "META"
                            | "MOTIONVECTORS"
                            | "OUTLINE"
                            | "PICKING"
                            | "SCENEPICKINGPASS"
                            | "SCENESELECTIONPASS"
                    );
                    let mut score = 100i32;
                    if looks_like_pass {
                        score -= 60;
                    }
                    if segs.len() == 2 {
                        score += 20;
                    } else if segs.len() > 3 {
                        score -= 15;
                    }
                    if best.as_ref().map(|(bs, _)| score > *bs).unwrap_or(true) {
                        best = Some((score, s));
                    }
                }
            }
        }
        pos += 4;
    }
    best.map(|(_, s)| {
        // Strip trailing known pass suffix as final safeguard (e.g. "CarrotPlanet/Vertex/SHADOWCASTER" -> "CarrotPlanet/Vertex")
        if let Some((prefix, last)) = s.rsplit_once('/') {
            let lu = last.to_ascii_uppercase();
            if prefix.contains('/')
                && matches!(
                    lu.as_str(),
                    "SHADOWCASTER"
                        | "DEPTHONLY"
                        | "DEPTHNORMALS"
                        | "UNIVERSALFORWARD"
                        | "FORWARDBASE"
                        | "FORWARDADD"
                        | "GBUFFER"
                        | "META"
                        | "MOTIONVECTORS"
                )
            {
                return prefix.to_string();
            }
        }
        s
    })
    .unwrap_or_else(|| "RecoveredShader".to_string())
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
    let has_prop = |name: &str| sh.properties.iter().any(|p| p.name == name);
    let has_tex2d = |name: &str| {
        sh.properties
            .iter()
            .any(|p| p.name == name && p.prop_type == 4 && p.tex_dim != 3 && p.tex_dim != 4)
    };
    let has_color = |name: &str| sh.properties.iter().any(|p| p.name == name && p.prop_type == 0);
    let has_scalar = |name: &str| {
        sh.properties
            .iter()
            .any(|p| p.name == name && (p.prop_type == 2 || p.prop_type == 3))
    };
    let tex_prop = if has_tex2d("_BaseMap") {
        Some("_BaseMap")
    } else if has_tex2d("_MainTex") {
        Some("_MainTex")
    } else {
        None
    };
    let color_prop = if has_color("_BaseColor") {
        Some("_BaseColor")
    } else if has_color("_Color") {
        Some("_Color")
    } else {
        None
    };
    let has_bump = has_tex2d("_BumpMap");
    let has_metallic = has_scalar("_Metallic");
    let smooth_prop = if has_scalar("_Smoothness") {
        Some("_Smoothness")
    } else if has_scalar("_Glossiness") {
        Some("_Glossiness")
    } else {
        None
    };
    let has_emission = has_color("_EmissionColor");
    let has_cull = has_scalar("_Cull");
    let use_vertex_color = sh.name.to_ascii_lowercase().contains("vertex")
        || has_prop("_Painted")
        || has_prop("_PatchColor")
        || has_prop("_BlushColor");

    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    SubShader");
    let _ = writeln!(out, "    {{");
    let _ = writeln!(out, "        Tags {{ \"RenderType\"=\"Opaque\" }}");
    let _ = writeln!(out, "        LOD 200");
    if has_cull {
        let _ = writeln!(out, "        Cull [_Cull]");
    }
    let _ = writeln!(out, "        CGPROGRAM");
    let _ = writeln!(out, "        #pragma surface surf Standard fullforwardshadows");
    let _ = writeln!(out, "        #pragma target 3.0");
    if let Some(tp) = tex_prop {
        let _ = writeln!(out, "        sampler2D {tp};");
    }
    if has_bump {
        let _ = writeln!(out, "        sampler2D _BumpMap;");
    }
    if let Some(cp) = color_prop {
        let _ = writeln!(out, "        fixed4 {cp};");
    }
    if has_metallic {
        let _ = writeln!(out, "        half _Metallic;");
    }
    if let Some(sp) = smooth_prop {
        let _ = writeln!(out, "        half {sp};");
    }
    if has_emission {
        let _ = writeln!(out, "        fixed4 _EmissionColor;");
    }
    let _ = writeln!(out, "        struct Input");
    let _ = writeln!(out, "        {{");
    if let Some(tp) = tex_prop {
        let _ = writeln!(out, "            float2 uv{tp};");
    } else {
        let _ = writeln!(out, "            float2 uv_MainTex;");
    }
    if has_bump {
        let _ = writeln!(out, "            float2 uv_BumpMap;");
    }
    if use_vertex_color {
        let _ = writeln!(out, "            float4 color : COLOR;");
    }
    let _ = writeln!(out, "        }};");
    let _ = writeln!(out, "        void surf(Input IN, inout SurfaceOutputStandard o)");
    let _ = writeln!(out, "        {{");
    match (tex_prop, color_prop) {
        (Some(tp), Some(cp)) => {
            let _ = writeln!(out, "            fixed4 c = tex2D({tp}, IN.uv{tp}) * {cp};");
        }
        (Some(tp), None) => {
            let _ = writeln!(out, "            fixed4 c = tex2D({tp}, IN.uv{tp});");
        }
        (None, Some(cp)) => {
            let _ = writeln!(out, "            fixed4 c = {cp};");
        }
        (None, None) => {
            let _ = writeln!(out, "            fixed4 c = fixed4(0.8, 0.8, 0.8, 1.0);");
        }
    }
    if use_vertex_color {
        let _ = writeln!(out, "            o.Albedo = c.rgb * lerp(float3(1.0, 1.0, 1.0), IN.color.rgb, 0.5);");
    } else {
        let _ = writeln!(out, "            o.Albedo = c.rgb;");
    }
    if has_bump {
        let _ = writeln!(out, "            o.Normal = UnpackNormal(tex2D(_BumpMap, IN.uv_BumpMap));");
    }
    if has_metallic {
        let _ = writeln!(out, "            o.Metallic = _Metallic;");
    }
    if let Some(sp) = smooth_prop {
        let _ = writeln!(out, "            o.Smoothness = {sp};");
    }
    if has_emission {
        let _ = writeln!(out, "            o.Emission = _EmissionColor.rgb;");
    }
    let _ = writeln!(out, "            o.Alpha = c.a;");
    let _ = writeln!(out, "        }}");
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
/// MeshFilters, MeshRenderers, and common physics/audio/lighting/script components, linking
/// recovered `.obj`/`.fbx` meshes, `.mat` materials, audio clips, and `.cs` scripts by GUID!
#[allow(clippy::too_many_arguments)]
pub fn export_prefabs(
    out_dir: &Path,
    source_label: &str,
    game_objects: &HashMap<i64, ParsedGameObject>,
    transforms: &HashMap<i64, ParsedTransform>,
    mesh_filters: &HashMap<i64, ParsedMeshFilter>,
    mesh_renderers: &HashMap<i64, ParsedMeshRenderer>,
    extras: &ComponentStore,
    mesh_guids: &HashMap<i64, String>,
    mat_guids: &HashMap<i64, String>,
    audio_guids: &HashMap<i64, String>,
    script_guid_resolver: &dyn Fn(i32, i64) -> Option<String>,
    generate_meta: bool,
) -> usize {
    if transforms.is_empty() {
        return 0;
    }
    let _ = fs::create_dir_all(out_dir);

    let mut mf_by_go: HashMap<i64, &ParsedMeshFilter> = HashMap::new();
    for mf in mesh_filters.values() {
        mf_by_go.insert(mf.game_object, mf);
    }
    let mut mr_by_go: HashMap<i64, &ParsedMeshRenderer> = HashMap::new();
    for mr in mesh_renderers.values() {
        mr_by_go.insert(mr.game_object, mr);
    }
    let mut smr_by_go: HashMap<i64, &ParsedSkinnedMeshRenderer> = HashMap::new();
    for smr in &extras.skinned_mesh_renderers {
        smr_by_go.insert(smr.game_object, smr);
    }

    let mut roots: Vec<&ParsedTransform> = transforms
        .values()
        .filter(|tr| tr.father == 0 || !transforms.contains_key(&tr.father))
        .collect();
    roots.sort_by_key(|tr| tr.path_id);

    let mut exported = 0usize;
    let mut used_names = HashSet::new();

    for root in roots {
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

        let has_content = order.iter().any(|tid| {
            transforms.get(tid).map(|tr| {
                mf_by_go.contains_key(&tr.game_object)
                    || smr_by_go.contains_key(&tr.game_object)
                    || extras.box_colliders.iter().any(|c| c.game_object == tr.game_object)
                    || extras.sphere_colliders.iter().any(|c| c.game_object == tr.game_object)
                    || extras.capsule_colliders.iter().any(|c| c.game_object == tr.game_object)
                    || extras.mesh_colliders.iter().any(|c| c.game_object == tr.game_object)
                    || extras.lights.iter().any(|c| c.game_object == tr.game_object)
                    || extras.cameras.iter().any(|c| c.game_object == tr.game_object)
                    || extras.audio_sources.iter().any(|c| c.game_object == tr.game_object)
                    || extras.mono_behaviours.iter().any(|c| c.game_object == tr.game_object)
            }).unwrap_or(false)
        });
        if order.len() <= 1 && !has_content {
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

        let y = render_hierarchy_yaml(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n",
            &order,
            Some(root.path_id),
            game_objects,
            transforms,
            &mf_by_go,
            &mr_by_go,
            &smr_by_go,
            extras,
            mesh_guids,
            mat_guids,
            audio_guids,
            script_guid_resolver,
        );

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

/// Reconstructs a full Unity `.unity` scene YAML file with complete GameObject hierarchies
/// and all parsed components (meshes, materials, colliders, lights, cameras, audio, scripts).
#[allow(clippy::too_many_arguments)]
pub fn write_full_scene_yaml(
    scene_path: &Path,
    scene_guid_key: &str,
    game_objects: &HashMap<i64, ParsedGameObject>,
    transforms: &HashMap<i64, ParsedTransform>,
    mesh_filters: &HashMap<i64, ParsedMeshFilter>,
    mesh_renderers: &HashMap<i64, ParsedMeshRenderer>,
    extras: &ComponentStore,
    mesh_guids: &HashMap<i64, String>,
    mat_guids: &HashMap<i64, String>,
    audio_guids: &HashMap<i64, String>,
    script_guid_resolver: &dyn Fn(i32, i64) -> Option<String>,
) -> Result<(), String> {
    let header = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
--- !u!29 &1\nOcclusionCullingSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_SceneGUID: 00000000000000000000000000000000\n\
--- !u!104 &2\nRenderSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 10\n  m_Fog: 0\n\
--- !u!157 &3\nLightmapSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 13\n";

    let mut mf_by_go: HashMap<i64, &ParsedMeshFilter> = HashMap::new();
    for mf in mesh_filters.values() {
        mf_by_go.insert(mf.game_object, mf);
    }
    let mut mr_by_go: HashMap<i64, &ParsedMeshRenderer> = HashMap::new();
    for mr in mesh_renderers.values() {
        mr_by_go.insert(mr.game_object, mr);
    }
    let mut smr_by_go: HashMap<i64, &ParsedSkinnedMeshRenderer> = HashMap::new();
    for smr in &extras.skinned_mesh_renderers {
        smr_by_go.insert(smr.game_object, smr);
    }

    let mut roots: Vec<&ParsedTransform> = transforms
        .values()
        .filter(|tr| tr.father == 0 || !transforms.contains_key(&tr.father))
        .collect();
    roots.sort_by_key(|tr| tr.path_id);

    let mut order: Vec<i64> = Vec::new();
    let mut visited = HashSet::new();
    for root in roots {
        let mut stack = vec![root.path_id];
        while let Some(tid) = stack.pop() {
            if !visited.insert(tid) || order.len() >= 20_000 {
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
    }

    let y = render_hierarchy_yaml(
        header,
        &order,
        None,
        game_objects,
        transforms,
        &mf_by_go,
        &mr_by_go,
        &smr_by_go,
        extras,
        mesh_guids,
        mat_guids,
        audio_guids,
        script_guid_resolver,
    );
    fs::write(scene_path, y).map_err(|e| format!("scene write failed: {e}"))?;
    write_asset_meta(scene_path, scene_guid_key)
}

#[allow(clippy::too_many_arguments)]
fn render_hierarchy_yaml(
    header: &str,
    order: &[i64],
    force_root_tid: Option<i64>,
    game_objects: &HashMap<i64, ParsedGameObject>,
    transforms: &HashMap<i64, ParsedTransform>,
    mf_by_go: &HashMap<i64, &ParsedMeshFilter>,
    mr_by_go: &HashMap<i64, &ParsedMeshRenderer>,
    smr_by_go: &HashMap<i64, &ParsedSkinnedMeshRenderer>,
    extras: &ComponentStore,
    mesh_guids: &HashMap<i64, String>,
    mat_guids: &HashMap<i64, String>,
    audio_guids: &HashMap<i64, String>,
    script_guid_resolver: &dyn Fn(i32, i64) -> Option<String>,
) -> String {
    let mut go_yaml_id: HashMap<i64, u64> = HashMap::new();
    let mut tr_yaml_id: HashMap<i64, u64> = HashMap::new();
    let mut next_id = 100001u64;
    let mut alloc = || {
        let id = next_id;
        next_id += 1;
        id
    };

    for &tid in order {
        if let Some(tr) = transforms.get(&tid) {
            go_yaml_id.insert(tr.game_object, alloc());
            tr_yaml_id.insert(tr.path_id, alloc());
        }
    }

    let mut y = String::from(header);
    for &tid in order {
        let Some(tr) = transforms.get(&tid) else { continue };
        let Some(go) = game_objects.get(&tr.game_object) else { continue };
        let gid = go_yaml_id[&go.path_id];
        let trid = tr_yaml_id[&tr.path_id];

        // Collect all component YAML blocks and IDs for this GameObject
        let mut comp_ids: Vec<u64> = vec![trid];
        let mut comp_yaml = String::new();

        if let Some(mf) = mf_by_go.get(&go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let mesh_ref = if mf.mesh_file_id == 0 {
                mesh_guids
                    .get(&mf.mesh_path_id)
                    .map(|g| format!("{{fileID: 4300000, guid: {g}, type: 3}}"))
                    .unwrap_or_else(|| "{fileID: 0}".to_string())
            } else {
                "{fileID: 0}".to_string()
            };
            let _ = writeln!(comp_yaml, "--- !u!33 &{cid}");
            let _ = writeln!(comp_yaml, "MeshFilter:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Mesh: {mesh_ref}");
        }

        if let Some(mr) = mr_by_go.get(&go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!23 &{cid}");
            let _ = writeln!(comp_yaml, "MeshRenderer:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Enabled: 1");
            write_material_refs(&mut comp_yaml, &mr.materials, mat_guids);
        }

        if let Some(smr) = smr_by_go.get(&go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let mesh_ref = if smr.mesh_file_id == 0 {
                mesh_guids
                    .get(&smr.mesh_path_id)
                    .map(|g| format!("{{fileID: 4300000, guid: {g}, type: 3}}"))
                    .unwrap_or_else(|| "{fileID: 0}".to_string())
            } else {
                "{fileID: 0}".to_string()
            };
            let _ = writeln!(comp_yaml, "--- !u!137 &{cid}");
            let _ = writeln!(comp_yaml, "SkinnedMeshRenderer:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Enabled: 1");
            let _ = writeln!(comp_yaml, "  m_Mesh: {mesh_ref}");
            write_material_refs(&mut comp_yaml, &smr.materials, mat_guids);
        }

        for bc in extras.box_colliders.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!65 &{cid}");
            let _ = writeln!(comp_yaml, "BoxCollider:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_IsTrigger: {}", if bc.is_trigger { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if bc.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Size: {{x: {}, y: {}, z: {}}}", bc.size[0], bc.size[1], bc.size[2]);
            let _ = writeln!(comp_yaml, "  m_Center: {{x: {}, y: {}, z: {}}}", bc.center[0], bc.center[1], bc.center[2]);
        }

        for sc in extras.sphere_colliders.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!135 &{cid}");
            let _ = writeln!(comp_yaml, "SphereCollider:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_IsTrigger: {}", if sc.is_trigger { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if sc.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Radius: {}", sc.radius);
            let _ = writeln!(comp_yaml, "  m_Center: {{x: {}, y: {}, z: {}}}", sc.center[0], sc.center[1], sc.center[2]);
        }

        for cc in extras.capsule_colliders.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!136 &{cid}");
            let _ = writeln!(comp_yaml, "CapsuleCollider:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_IsTrigger: {}", if cc.is_trigger { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if cc.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Radius: {}", cc.radius);
            let _ = writeln!(comp_yaml, "  m_Height: {}", cc.height);
            let _ = writeln!(comp_yaml, "  m_Direction: {}", cc.direction);
            let _ = writeln!(comp_yaml, "  m_Center: {{x: {}, y: {}, z: {}}}", cc.center[0], cc.center[1], cc.center[2]);
        }

        for mc in extras.mesh_colliders.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let mesh_ref = if mc.mesh_file_id == 0 {
                mesh_guids
                    .get(&mc.mesh_path_id)
                    .map(|g| format!("{{fileID: 4300000, guid: {g}, type: 3}}"))
                    .unwrap_or_else(|| "{fileID: 0}".to_string())
            } else {
                "{fileID: 0}".to_string()
            };
            let _ = writeln!(comp_yaml, "--- !u!64 &{cid}");
            let _ = writeln!(comp_yaml, "MeshCollider:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_IsTrigger: {}", if mc.is_trigger { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if mc.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Convex: {}", if mc.convex { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Mesh: {mesh_ref}");
        }

        for rb in extras.rigidbodies.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!54 &{cid}");
            let _ = writeln!(comp_yaml, "Rigidbody:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Mass: {}", rb.mass);
            let _ = writeln!(comp_yaml, "  m_LinearDamping: {}", rb.drag);
            let _ = writeln!(comp_yaml, "  m_AngularDamping: {}", rb.angular_drag);
            let _ = writeln!(comp_yaml, "  m_UseGravity: {}", if rb.use_gravity { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_IsKinematic: {}", if rb.is_kinematic { 1 } else { 0 });
        }

        for lt in extras.lights.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!108 &{cid}");
            let _ = writeln!(comp_yaml, "Light:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if lt.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_Type: {}", lt.light_type);
            let _ = writeln!(comp_yaml, "  m_Color: {{r: {}, g: {}, b: {}, a: {}}}", lt.color[0], lt.color[1], lt.color[2], lt.color[3]);
            let _ = writeln!(comp_yaml, "  m_Intensity: {}", lt.intensity);
            let _ = writeln!(comp_yaml, "  m_Range: {}", lt.range);
            let _ = writeln!(comp_yaml, "  m_SpotAngle: {}", lt.spot_angle);
        }

        for cam in extras.cameras.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!20 &{cid}");
            let _ = writeln!(comp_yaml, "Camera:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if cam.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_ClearFlags: {}", cam.clear_flags);
            let _ = writeln!(comp_yaml, "  m_BackGroundColor: {{r: {}, g: {}, b: {}, a: {}}}", cam.bg_color[0], cam.bg_color[1], cam.bg_color[2], cam.bg_color[3]);
        }

        for au in extras.audio_sources.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let clip_ref = if au.clip_file_id == 0 {
                audio_guids
                    .get(&au.clip_path_id)
                    .map(|g| format!("{{fileID: 8300000, guid: {g}, type: 3}}"))
                    .unwrap_or_else(|| "{fileID: 0}".to_string())
            } else {
                "{fileID: 0}".to_string()
            };
            let _ = writeln!(comp_yaml, "--- !u!82 &{cid}");
            let _ = writeln!(comp_yaml, "AudioSource:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if au.enabled { 1 } else { 0 });
            let _ = writeln!(comp_yaml, "  m_audioClip: {clip_ref}");
        }

        for anim in extras.animators.iter().filter(|c| c.game_object == go.path_id) {
            let cid = alloc();
            comp_ids.push(cid);
            let _ = writeln!(comp_yaml, "--- !u!95 &{cid}");
            let _ = writeln!(comp_yaml, "Animator:");
            let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
            let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
            let _ = writeln!(comp_yaml, "  m_Enabled: {}", if anim.enabled { 1 } else { 0 });
        }

        for mb in extras.mono_behaviours.iter().filter(|c| c.game_object == go.path_id) {
            if let Some(sguid) = script_guid_resolver(mb.script_file_id, mb.script_path_id) {
                let cid = alloc();
                comp_ids.push(cid);
                let _ = writeln!(comp_yaml, "--- !u!114 &{cid}");
                let _ = writeln!(comp_yaml, "MonoBehaviour:");
                let _ = writeln!(comp_yaml, "  m_ObjectHideFlags: 0");
                let _ = writeln!(comp_yaml, "  m_GameObject: {{fileID: {gid}}}");
                let _ = writeln!(comp_yaml, "  m_Enabled: {}", if mb.enabled { 1 } else { 0 });
                let _ = writeln!(comp_yaml, "  m_Script: {{fileID: 11500000, guid: {sguid}, type: 3}}");
                let _ = writeln!(comp_yaml, "  m_Name: {}", escape_yaml(&mb.name));
            }
        }

        let _ = writeln!(y, "--- !u!1 &{gid}");
        let _ = writeln!(y, "GameObject:");
        let _ = writeln!(y, "  m_ObjectHideFlags: 0");
        let _ = writeln!(y, "  m_Component:");
        for id in comp_ids {
            let _ = writeln!(y, "  - component: {{fileID: {id}}}");
        }
        let _ = writeln!(y, "  m_Layer: {}", go.layer);
        let _ = writeln!(y, "  m_Name: {}", escape_yaml(&go.name));
        let _ = writeln!(y, "  m_TagString: Untagged");
        let _ = writeln!(y, "  m_IsActive: {}", if go.is_active { 1 } else { 0 });

        let father_id = if force_root_tid == Some(tr.path_id) {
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
        y.push_str(&comp_yaml);
    }
    y
}

fn write_material_refs(
    out: &mut String,
    materials: &[(i32, i64)],
    mat_guids: &HashMap<i64, String>,
) {
    if materials.is_empty() {
        let _ = writeln!(out, "  m_Materials: []");
    } else {
        let _ = writeln!(out, "  m_Materials:");
        for &(mfid_p, mpid_p) in materials {
            if mfid_p == 0 {
                if let Some(mtguid) = mat_guids.get(&mpid_p) {
                    let _ = writeln!(out, "  - {{fileID: 2100000, guid: {mtguid}, type: 2}}");
                    continue;
                }
            }
            let _ = writeln!(out, "  - {{fileID: 0}}");
        }
    }
}

pub fn parse_box_collider(data: &[u8], big_endian: bool, u_maj: u32, u_min: u32) -> Result<ParsedBoxCollider, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let _mat = read_pptr(&mut r)?;
    if u_maj > 2022 || (u_maj == 2022 && u_min >= 2) {
        let _ = r.skip(12); // m_IncludeLayers, m_ExcludeLayers, m_LayerOverridePriority
        let is_trigger = r.read_bool()?;
        let _provides_contacts = r.read_bool()?;
        r.align4()?;
        let enabled = r.read_bool().unwrap_or(true);
        r.align4()?;
        let sx = r.read_f32()?;
        let sy = r.read_f32()?;
        let sz = r.read_f32()?;
        let cx = r.read_f32().unwrap_or(0.0);
        let cy = r.read_f32().unwrap_or(0.0);
        let cz = r.read_f32().unwrap_or(0.0);
        Ok(ParsedBoxCollider {
            game_object,
            enabled,
            is_trigger,
            size: [clean_pos(sx, 1.0), clean_pos(sy, 1.0), clean_pos(sz, 1.0)],
            center: [clean_fin(cx), clean_fin(cy), clean_fin(cz)],
        })
    } else {
        let is_trigger = r.read_bool()?;
        r.align4()?;
        let enabled = r.read_bool().unwrap_or(true);
        r.align4()?;
        let sx = r.read_f32()?;
        let sy = r.read_f32()?;
        let sz = r.read_f32()?;
        let cx = r.read_f32().unwrap_or(0.0);
        let cy = r.read_f32().unwrap_or(0.0);
        let cz = r.read_f32().unwrap_or(0.0);
        Ok(ParsedBoxCollider {
            game_object,
            enabled,
            is_trigger,
            size: [clean_pos(sx, 1.0), clean_pos(sy, 1.0), clean_pos(sz, 1.0)],
            center: [clean_fin(cx), clean_fin(cy), clean_fin(cz)],
        })
    }
}

pub fn parse_sphere_collider(data: &[u8], big_endian: bool, u_maj: u32, u_min: u32) -> Result<ParsedSphereCollider, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let _mat = read_pptr(&mut r)?;
    let is_trigger = if u_maj > 2022 || (u_maj == 2022 && u_min >= 2) {
        let _ = r.skip(12);
        let t = r.read_bool()?;
        let _provides = r.read_bool()?;
        t
    } else {
        r.read_bool()?
    };
    r.align4()?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let radius = clean_pos(r.read_f32()?, 0.5);
    let cx = clean_fin(r.read_f32().unwrap_or(0.0));
    let cy = clean_fin(r.read_f32().unwrap_or(0.0));
    let cz = clean_fin(r.read_f32().unwrap_or(0.0));
    Ok(ParsedSphereCollider { game_object, enabled, is_trigger, radius, center: [cx, cy, cz] })
}

pub fn parse_capsule_collider(data: &[u8], big_endian: bool, u_maj: u32, u_min: u32) -> Result<ParsedCapsuleCollider, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let _mat = read_pptr(&mut r)?;
    let is_trigger = if u_maj > 2022 || (u_maj == 2022 && u_min >= 2) {
        let _ = r.skip(12);
        let t = r.read_bool()?;
        let _p = r.read_bool()?;
        t
    } else {
        r.read_bool()?
    };
    r.align4()?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let radius = clean_pos(r.read_f32()?, 0.5);
    let height = clean_pos(r.read_f32()?, 2.0);
    let direction = r.read_i32().unwrap_or(1).clamp(0, 2);
    let cx = clean_fin(r.read_f32().unwrap_or(0.0));
    let cy = clean_fin(r.read_f32().unwrap_or(0.0));
    let cz = clean_fin(r.read_f32().unwrap_or(0.0));
    Ok(ParsedCapsuleCollider { game_object, enabled, is_trigger, radius, height, direction, center: [cx, cy, cz] })
}

pub fn parse_mesh_collider(data: &[u8], big_endian: bool, u_maj: u32, u_min: u32) -> Result<ParsedMeshCollider, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let _mat = read_pptr(&mut r)?;
    let is_trigger = if u_maj > 2022 || (u_maj == 2022 && u_min >= 2) {
        let _ = r.skip(12);
        let t = r.read_bool()?;
        let _p = r.read_bool()?;
        t
    } else {
        r.read_bool()?
    };
    r.align4()?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let convex = r.read_bool().unwrap_or(false);
    r.align4()?;
    let _cooking = r.read_i32().unwrap_or(0);
    let (mesh_file_id, mesh_path_id) = read_pptr(&mut r).unwrap_or((0, 0));
    Ok(ParsedMeshCollider { game_object, enabled, is_trigger, convex, mesh_file_id, mesh_path_id })
}

pub fn parse_rigidbody(data: &[u8], big_endian: bool) -> Result<ParsedRigidbody, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let mass = clean_pos(r.read_f32()?, 1.0);
    let drag = clean_fin(r.read_f32().unwrap_or(0.0));
    let angular_drag = clean_fin(r.read_f32().unwrap_or(0.05));
    let use_gravity = r.read_bool().unwrap_or(true);
    let is_kinematic = r.read_bool().unwrap_or(false);
    Ok(ParsedRigidbody { game_object, mass, drag, angular_drag, use_gravity, is_kinematic })
}

pub fn parse_light(data: &[u8], big_endian: bool) -> Result<ParsedLight, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let light_type = r.read_i32().unwrap_or(2).clamp(0, 4);
    let cr = clean_fin(r.read_f32().unwrap_or(1.0));
    let cg = clean_fin(r.read_f32().unwrap_or(1.0));
    let cb = clean_fin(r.read_f32().unwrap_or(1.0));
    let ca = clean_fin(r.read_f32().unwrap_or(1.0));
    let intensity = clean_pos(r.read_f32().unwrap_or(1.0), 1.0);
    let range = clean_pos(r.read_f32().unwrap_or(10.0), 10.0);
    let spot_angle = clean_pos(r.read_f32().unwrap_or(30.0), 30.0);
    Ok(ParsedLight { game_object, enabled, light_type, color: [cr, cg, cb, ca], intensity, range, spot_angle })
}

pub fn parse_camera(data: &[u8], big_endian: bool) -> Result<ParsedCamera, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let clear_flags = r.read_u32().unwrap_or(1);
    let br = clean_fin(r.read_f32().unwrap_or(0.19));
    let bg = clean_fin(r.read_f32().unwrap_or(0.30));
    let bb = clean_fin(r.read_f32().unwrap_or(0.47));
    let ba = clean_fin(r.read_f32().unwrap_or(0.0));
    Ok(ParsedCamera { game_object, enabled, clear_flags, bg_color: [br, bg, bb, ba] })
}

pub fn parse_audio_source(data: &[u8], big_endian: bool) -> Result<ParsedAudioSource, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let _mixer_group = read_pptr(&mut r).unwrap_or((0, 0));
    let (clip_file_id, clip_path_id) = read_pptr(&mut r).unwrap_or((0, 0));
    Ok(ParsedAudioSource { game_object, enabled, clip_file_id, clip_path_id })
}

pub fn parse_animator(data: &[u8], big_endian: bool) -> Result<ParsedAnimator, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let enabled = r.read_bool().unwrap_or(true);
    Ok(ParsedAnimator { game_object, enabled })
}

pub fn parse_skinned_mesh_renderer(
    data: &[u8],
    big_endian: bool,
    path_id: i64,
    valid_material_ids: &HashSet<i64>,
    valid_mesh_ids: &HashSet<i64>,
) -> Result<ParsedSkinnedMeshRenderer, String> {
    let mr = parse_mesh_renderer(data, big_endian, path_id, valid_material_ids)?;
    let mut mesh_file_id = 0;
    let mut mesh_path_id = 0;
    let max_scan = data.len().saturating_sub(12).min(512);
    for off in (0x60..=max_scan).step_by(4) {
        let mut sr = BinaryReader::new(data, big_endian);
        if sr.seek(off).is_err() {
            break;
        }
        if let Ok((fid, pid)) = read_pptr(&mut sr) {
            if fid == 0 && valid_mesh_ids.contains(&pid) {
                mesh_file_id = fid;
                mesh_path_id = pid;
                break;
            }
        }
    }
    Ok(ParsedSkinnedMeshRenderer {
        path_id,
        game_object: mr.game_object,
        materials: mr.materials,
        mesh_file_id,
        mesh_path_id,
    })
}

pub fn parse_mono_behaviour(data: &[u8], big_endian: bool, path_id: i64) -> Result<ParsedMonoBehaviour, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let (_, game_object) = read_pptr(&mut r)?;
    let enabled = r.read_bool().unwrap_or(true);
    r.align4()?;
    let (script_file_id, script_path_id) = read_pptr(&mut r)?;
    let name = r.read_aligned_string().unwrap_or_default();
    Ok(ParsedMonoBehaviour {
        path_id,
        game_object,
        enabled,
        script_file_id,
        script_path_id,
        name,
    })
}

fn clean_fin(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn clean_pos(v: f32, def: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { def }
}

fn escape_yaml(s: &str) -> String {
    s.replace('\n', " ").replace('\r', "").replace(':', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_name_strips_pass_suffix_and_prefers_real_name() {
        let mut buf = Vec::new();
        let push_str = |b: &mut Vec<u8>, s: &str| {
            b.extend_from_slice(&(s.len() as u32).to_le_bytes());
            b.extend_from_slice(s.as_bytes());
            while b.len() % 4 != 0 {
                b.push(0);
            }
        };
        push_str(&mut buf, "CarrotPlanet/Vertex/SHADOWCASTER");
        assert_eq!(find_shader_name(&buf, ""), "CarrotPlanet/Vertex");

        push_str(&mut buf, "CarrotPlanet/Vertex");
        assert_eq!(find_shader_name(&buf, ""), "CarrotPlanet/Vertex");
    }

    #[test]
    fn scene_and_collider_yaml_roundtrip_smoke() {
        let mut gos = HashMap::new();
        gos.insert(
            1,
            ParsedGameObject {
                path_id: 1,
                name: "Crate".into(),
                layer: 0,
                tag: 0,
                is_active: true,
                components: vec![(0, 2), (0, 3)],
            },
        );
        let mut trs = HashMap::new();
        trs.insert(
            2,
            ParsedTransform {
                path_id: 2,
                game_object: 1,
                local_rot: [0.0, 0.0, 0.0, 1.0],
                local_pos: [1.0, 2.0, 3.0],
                local_scale: [1.0, 1.0, 1.0],
                children: vec![],
                father: 0,
            },
        );
        let mut extras = ComponentStore::default();
        extras.box_colliders.push(ParsedBoxCollider {
            game_object: 1,
            enabled: true,
            is_trigger: false,
            size: [1.0, 2.0, 3.0],
            center: [0.0, 0.5, 0.0],
        });
        let mesh_g = HashMap::new();
        let mat_g = HashMap::new();
        let aud_g = HashMap::new();
        let resolver = |_: i32, _: i64| None;

        let out = render_hierarchy_yaml(
            "%YAML 1.1\n",
            &[2],
            None,
            &gos,
            &trs,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &extras,
            &mesh_g,
            &mat_g,
            &aud_g,
            &resolver,
        );
        assert!(out.contains("BoxCollider:"));
        assert!(out.contains("m_Size: {x: 1, y: 2, z: 3}"));
        assert!(out.contains("m_LocalPosition: {x: 1, y: 2, z: 3}"));
    }
}
