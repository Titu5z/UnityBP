use std::fmt::Write as _;

use crate::binary::{f16_to_f32, read_f32_le, read_i16_le, read_u16_le, BinaryReader};
use crate::unity::texture::ResourceResolver;

#[derive(Debug)]
pub struct ExportedMesh {
    pub name: String,
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub obj_text: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub tri_indices: Vec<[u32; 3]>,
}

#[derive(Debug, Clone, Copy)]
struct SubMesh {
    first_byte: u32,
    index_count: u32,
    topology: i32,
}

#[derive(Debug, Clone, Copy)]
struct ChannelInfo {
    stream: u8,
    offset: u8,
    format: u8,
    dimension: u8,
}

/// Best-effort Unity Mesh (ClassID 43) parser & Wavefront OBJ exporter.
/// Supports Unity 2017–2023+/Unity 6 uncompressed VertexData (inline and `.resS` streamed).
pub fn extract_mesh_obj(
    data: &[u8],
    big_endian: bool,
    unity_major: u32,
    unity_minor: u32,
    resolver: ResourceResolver<'_>,
) -> Result<ExportedMesh, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;

    // m_SubMeshes vector
    let submesh_count = r.read_i32()?;
    if submesh_count < 0 || submesh_count > 10_000 {
        return Err(format!("Mesh '{name}': invalid submesh count {submesh_count}"));
    }

    let mut submeshes = Vec::with_capacity(submesh_count as usize);
    for _ in 0..submesh_count {
        let first_byte = r.read_u32()?;
        let index_count = r.read_u32()?;
        let topology = r.read_i32()?;
        let _base_vertex = r.read_u32()?;
        if unity_major > 2017 || (unity_major == 2017 && unity_minor >= 3) {
            let _first_vertex = r.read_u32()?;
            let _vertex_count = r.read_u32()?;
        }
        // localAABB (Vector3 center + Vector3 extent = 24 bytes)
        r.skip(24)?;
        submeshes.push(SubMesh {
            first_byte,
            index_count,
            topology,
        });
    }

    // m_Shapes (BlendShapeData)
    skip_blend_shapes(&mut r, unity_major)?;

    // m_BindPose (vector<Matrix4x4f>)
    let bind_pose_count = r.read_i32()?;
    if bind_pose_count < 0 || bind_pose_count > 100_000 {
        return Err(format!("Mesh '{name}': invalid bindPose count"));
    }
    r.skip((bind_pose_count as usize) * 64)?;

    // m_BoneNameHashes (vector<uint32>)
    let bone_hash_count = r.read_i32()?;
    if bone_hash_count < 0 || bone_hash_count > 100_000 {
        return Err(format!("Mesh '{name}': invalid boneNameHashes count"));
    }
    r.skip((bone_hash_count as usize) * 4)?;

    // m_RootBoneNameHash (uint32)
    r.skip(4)?;

    // m_BonesAABB (2019.1+)
    if unity_major >= 2019 {
        let bones_aabb_count = r.read_i32()?;
        if bones_aabb_count < 0 || bones_aabb_count > 100_000 {
            return Err(format!("Mesh '{name}': invalid bonesAABB count"));
        }
        r.skip((bones_aabb_count as usize) * 24)?;
    }

    // m_VariableBoneCountWeights (2019.1+)
    if unity_major >= 2019 {
        let w_count = r.read_i32()?;
        if w_count < 0 || w_count > 100_000 {
            return Err(format!("Mesh '{name}': invalid variableBoneCountWeights"));
        }
        r.skip((w_count as usize) * 4)?;
    }

    let mesh_compression = r.read_u8()?;
    let _is_readable = r.read_bool()?;
    let _keep_vertices = r.read_bool()?;
    let _keep_indices = r.read_bool()?;
    r.align4()?;

    if mesh_compression != 0 {
        return Err(format!(
            "Mesh '{name}': mesh compression ({mesh_compression}) is not yet supported for OBJ export"
        ));
    }

    // m_IndexFormat (2017.3+): 0 = UInt16, 1 = UInt32
    let index_format = if unity_major > 2017 || (unity_major == 2017 && unity_minor >= 3) {
        r.read_i32()?
    } else {
        0
    };

    // m_IndexBuffer (vector<uint8>)
    let index_buf_len = r.read_i32()?;
    if index_buf_len < 0 || (index_buf_len as usize) > r.remaining() {
        return Err(format!("Mesh '{name}': invalid index buffer size"));
    }
    let index_buffer = r.read_bytes(index_buf_len as usize)?.to_vec();
    r.align4()?;

    // m_VertexData (Unity 2018+)
    let vertex_count = if unity_major >= 2018 {
        r.read_u32()? as usize
    } else {
        let _cur_channels = r.read_u32()?;
        r.read_u32()? as usize
    };

    let channel_count = r.read_i32()?;
    if channel_count < 0 || channel_count > 64 {
        return Err(format!("Mesh '{name}': invalid vertex channel count"));
    }
    let mut channels = Vec::with_capacity(channel_count as usize);
    for _ in 0..channel_count {
        let stream = r.read_u8()?;
        let offset = r.read_u8()?;
        let format = r.read_u8()?;
        let dimension = r.read_u8()? & 0x0F; // upper nibble holds flags in newer Unity
        channels.push(ChannelInfo {
            stream,
            offset,
            format,
            dimension,
        });
    }

    let data_size = r.read_i32()?;
    let mut vertex_data = if data_size > 0 && (data_size as usize) <= r.remaining() {
        let v = r.read_bytes(data_size as usize)?.to_vec();
        r.align4()?;
        v
    } else {
        r.align4()?;
        Vec::new()
    };

    // Try skipping CompressedMesh + LocalAABB + MeshUsageFlags + BakedConvex/Triangle + MeshMetrics to find m_StreamData
    if vertex_data.is_empty() && vertex_count > 0 {
        if let Some(streamed) = try_read_stream_data(&mut r, unity_major, resolver) {
            vertex_data = streamed;
        }
    }

    if vertex_count == 0 || vertex_data.is_empty() {
        return Err(format!("Mesh '{name}': no vertex data available"));
    }

    // Calculate per-stream strides and byte base offsets (Unity aligns each stream to 16 bytes)
    let max_stream = channels.iter().map(|c| c.stream).max().unwrap_or(0) as usize;
    let mut strides = vec![0usize; max_stream + 1];
    for ch in &channels {
        if ch.dimension == 0 {
            continue;
        }
        let comp_size = vertex_format_size(ch.format, unity_major);
        let end = (ch.offset as usize) + (ch.dimension as usize) * comp_size;
        if end > strides[ch.stream as usize] {
            strides[ch.stream as usize] = end;
        }
    }
    let mut stream_offsets = vec![0usize; max_stream + 1];
    let mut running = 0usize;
    for s in 0..=max_stream {
        stream_offsets[s] = running;
        running += strides[s] * vertex_count;
        let rem = running % 16;
        if rem != 0 {
            running += 16 - rem;
        }
    }

    // Channel 0 = Position, Channel 1 = Normal, Channel 3 = Color (Unity 2018+), Channel 4 = UV0
    let pos_ch = channels
        .get(0)
        .filter(|c| c.dimension >= 3)
        .ok_or_else(|| format!("Mesh '{name}': missing vertex position channel"))?;
    let norm_ch = channels.get(1).filter(|c| c.dimension >= 3);
    let col_ch = channels.get(3).filter(|c| c.dimension == 4);
    let uv_ch = channels
        .get(4)
        .filter(|c| c.dimension >= 2)
        .or_else(|| channels.get(3).filter(|c| c.dimension == 2));

    let mut positions = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let base = stream_offsets[pos_ch.stream as usize]
            + i * strides[pos_ch.stream as usize]
            + pos_ch.offset as usize;
        let v = read_vec_attr(&vertex_data, base, pos_ch.format, 3, unity_major)
            .ok_or_else(|| format!("Mesh '{name}': vertex position read out of bounds"))?;
        positions.push([-v[0], v[1], v[2]]); // Unity LH -> OBJ RH
    }

    let mut normals = Vec::new();
    if let Some(nc) = norm_ch {
        normals.reserve(vertex_count);
        for i in 0..vertex_count {
            let base = stream_offsets[nc.stream as usize]
                + i * strides[nc.stream as usize]
                + nc.offset as usize;
            if let Some(v) = read_vec_attr(&vertex_data, base, nc.format, 3, unity_major) {
                normals.push([-v[0], v[1], v[2]]);
            } else {
                normals.push([0.0, 1.0, 0.0]);
            }
        }
    }

    let mut uvs = Vec::new();
    if let Some(uc) = uv_ch {
        uvs.reserve(vertex_count);
        for i in 0..vertex_count {
            let base = stream_offsets[uc.stream as usize]
                + i * strides[uc.stream as usize]
                + uc.offset as usize;
            if let Some(v) = read_vec_attr(&vertex_data, base, uc.format, 2, unity_major) {
                uvs.push([v[0], v[1]]);
            } else {
                uvs.push([0.0, 0.0]);
            }
        }
    }

    let mut colors = Vec::new();
    if let Some(cc) = col_ch {
        colors.reserve(vertex_count);
        for i in 0..vertex_count {
            let base = stream_offsets[cc.stream as usize]
                + i * strides[cc.stream as usize]
                + cc.offset as usize;
            if let Some(c) = read_vec4_attr(&vertex_data, base, cc.format, unity_major) {
                colors.push(c);
            } else {
                colors.push([1.0, 1.0, 1.0, 1.0]);
            }
        }
    }

    let clean_name = sanitize_obj_name(&name);
    let mut obj = String::with_capacity(vertex_count * 48);
    let _ = writeln!(obj, "# Exported by UnityBP");
    let _ = writeln!(obj, "# Mesh: {name} (vertices: {vertex_count})");

    for p in &positions {
        let _ = writeln!(obj, "v {:.6} {:.6} {:.6}", p[0], p[1], p[2]);
    }
    for uv in &uvs {
        let _ = writeln!(obj, "vt {:.6} {:.6}", uv[0], uv[1]);
    }
    for n in &normals {
        let _ = writeln!(obj, "vn {:.6} {:.6} {:.6}", n[0], n[1], n[2]);
    }

    let has_uv = uvs.len() == vertex_count;
    let has_n = normals.len() == vertex_count;
    let mut tri_count = 0usize;
    let mut tri_indices = Vec::new();
    let multi_submesh = submeshes.iter().filter(|s| s.topology == 0).count() > 1;

    for (sm_idx, sm) in submeshes.iter().enumerate() {
        if sm.topology != 0 {
            continue; // Triangles only
        }
        // Single-submesh uses `g <MeshName>` cleanly without an empty `o` parent node in Unity.
        if multi_submesh {
            let _ = writeln!(obj, "g {clean_name}_submesh_{sm_idx}");
        } else {
            let _ = writeln!(obj, "g {clean_name}");
        }
        let idx_size = if index_format == 1 { 4 } else { 2 };
        let start = sm.first_byte as usize;
        let count = sm.index_count as usize;

        let mut i = 0;
        while i + 2 < count {
            let i0 = read_index(&index_buffer, start + i * idx_size, index_format);
            let i1 = read_index(&index_buffer, start + (i + 1) * idx_size, index_format);
            let i2 = read_index(&index_buffer, start + (i + 2) * idx_size, index_format);
            if let (Some(a), Some(b), Some(c)) = (i0, i1, i2) {
                if (a as usize) < vertex_count
                    && (b as usize) < vertex_count
                    && (c as usize) < vertex_count
                {
                    // Reverse winding because X axis was flipped
                    tri_indices.push([a, c, b]);
                    let (a1, b1, c1) = (a + 1, c + 1, b + 1);
                    if has_uv && has_n {
                        let _ = writeln!(obj, "f {a1}/{a1}/{a1} {b1}/{b1}/{b1} {c1}/{c1}/{c1}");
                    } else if has_uv {
                        let _ = writeln!(obj, "f {a1}/{a1} {b1}/{b1} {c1}/{c1}");
                    } else if has_n {
                        let _ = writeln!(obj, "f {a1}//{a1} {b1}//{b1} {c1}//{c1}");
                    } else {
                        let _ = writeln!(obj, "f {a1} {b1} {c1}");
                    }
                    tri_count += 1;
                }
            }
            i += 3;
        }
    }

    if tri_count == 0 {
        return Err(format!("Mesh '{name}': no triangle faces decoded"));
    }

    Ok(ExportedMesh {
        name,
        vertex_count,
        triangle_count: tri_count,
        obj_text: obj,
        positions,
        normals,
        uvs,
        colors,
        tri_indices,
    })
}

/// Renders a clean, Unity-verified ASCII FBX 7.4 mesh file (positions, normals, UVs, triangles).
/// Includes all FBX 7.4 spec sections required by Autodesk FBX SDK / Unity FBXImporter / Blender.
pub fn render_ascii_fbx(mesh: &ExportedMesh) -> String {
    let clean = sanitize_obj_name(&mesh.name);
    let mut out = String::with_capacity(mesh.vertex_count * 64 + 2048);
    let _ = writeln!(out, "; FBX 7.4.0 project file");
    let _ = writeln!(out, "; Generated by UnityBP");
    let _ = writeln!(out, "FBXHeaderExtension:  {{");
    let _ = writeln!(out, "\tFBXHeaderVersion: 1003");
    let _ = writeln!(out, "\tFBXVersion: 7400");
    let _ = writeln!(out, "\tCreationTimeStamp:  {{");
    let _ = writeln!(out, "\t\tVersion: 1000");
    let _ = writeln!(out, "\t\tYear: 2026");
    let _ = writeln!(out, "\t\tMonth: 1");
    let _ = writeln!(out, "\t\tDay: 1");
    let _ = writeln!(out, "\t\tHour: 0");
    let _ = writeln!(out, "\t\tMinute: 0");
    let _ = writeln!(out, "\t\tSecond: 0");
    let _ = writeln!(out, "\t\tMillisecond: 0");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "\tCreator: \"UnityBP\"");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "GlobalSettings:  {{");
    let _ = writeln!(out, "\tVersion: 1000");
    let _ = writeln!(out, "\tProperties70:  {{");
    let _ = writeln!(out, "\t\tP: \"UpAxis\", \"int\", \"Integer\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"UpAxisSign\", \"int\", \"Integer\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"FrontAxis\", \"int\", \"Integer\", \"\",2");
    let _ = writeln!(out, "\t\tP: \"FrontAxisSign\", \"int\", \"Integer\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"CoordAxis\", \"int\", \"Integer\", \"\",0");
    let _ = writeln!(out, "\t\tP: \"CoordAxisSign\", \"int\", \"Integer\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"OriginalUpAxis\", \"int\", \"Integer\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"OriginalUpAxisSign\", \"int\", \"Integer\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"UnitScaleFactor\", \"double\", \"Number\", \"\",1");
    let _ = writeln!(out, "\t\tP: \"OriginalUnitScaleFactor\", \"double\", \"Number\", \"\",1");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "Documents:  {{");
    let _ = writeln!(out, "\tCount: 1");
    let _ = writeln!(out, "\tDocument: 100000, \"\", \"Scene\" {{");
    let _ = writeln!(out, "\t\tProperties70:  {{");
    let _ = writeln!(out, "\t\t\tP: \"SourceObject\", \"object\", \"\", \"\"");
    let _ = writeln!(out, "\t\t\tP: \"ActiveAnimStackName\", \"KString\", \"\", \"\", \"\"");
    let _ = writeln!(out, "\t\t}}");
    let _ = writeln!(out, "\t\tRootNode: 0");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "References:  {{");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "Definitions:  {{");
    let _ = writeln!(out, "\tVersion: 100");
    let _ = writeln!(out, "\tCount: 3");
    let _ = writeln!(out, "\tObjectType: \"GlobalSettings\" {{");
    let _ = writeln!(out, "\t\tCount: 1");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "\tObjectType: \"Model\" {{");
    let _ = writeln!(out, "\t\tCount: 1");
    let _ = writeln!(out, "\t\tPropertyTemplate: \"FbxNode\" {{");
    let _ = writeln!(out, "\t\t\tProperties70:  {{");
    let _ = writeln!(out, "\t\t\t\tP: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",0,0,0");
    let _ = writeln!(out, "\t\t\t\tP: \"Lcl Rotation\", \"Lcl Rotation\", \"\", \"A\",0,0,0");
    let _ = writeln!(out, "\t\t\t\tP: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",1,1,1");
    let _ = writeln!(out, "\t\t\t\tP: \"Visibility\", \"Visibility\", \"\", \"A\",1");
    let _ = writeln!(out, "\t\t\t}}");
    let _ = writeln!(out, "\t\t}}");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "\tObjectType: \"Geometry\" {{");
    let _ = writeln!(out, "\t\tCount: 1");
    let _ = writeln!(out, "\t\tPropertyTemplate: \"FbxMesh\" {{");
    let _ = writeln!(out, "\t\t\tProperties70:  {{");
    let _ = writeln!(out, "\t\t\t\tP: \"Primary Visibility\", \"bool\", \"\", \"\",1");
    let _ = writeln!(out, "\t\t\t}}");
    let _ = writeln!(out, "\t\t}}");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "Objects:  {{");
    let _ = writeln!(out, "\tGeometry: 100001, \"Geometry::{clean}\", \"Mesh\" {{");

    // Vertices (wrapped lines so FBX SDK never hits its ASCII line-length limit)
    let v_flat: Vec<String> = mesh
        .positions
        .iter()
        .flat_map(|p| [format!("{:.5}", p[0]), format!("{:.5}", p[1]), format!("{:.5}", p[2])])
        .collect();
    let _ = writeln!(out, "\t\tVertices: *{} {{", v_flat.len());
    write_fbx_array(&mut out, &v_flat, "\t\t\t");
    let _ = writeln!(out, "\t\t}}");

    // PolygonVertexIndex (FBX marks last vertex of each polygon with bitwise NOT `~idx`)
    let i_flat: Vec<String> = mesh
        .tri_indices
        .iter()
        .flat_map(|t| {
            [
                t[0].to_string(),
                t[1].to_string(),
                (!(t[2] as i32)).to_string(),
            ]
        })
        .collect();
    let _ = writeln!(out, "\t\tPolygonVertexIndex: *{} {{", i_flat.len());
    write_fbx_array(&mut out, &i_flat, "\t\t\t");
    let _ = writeln!(out, "\t\t}}");
    let _ = writeln!(out, "\t\tGeometryVersion: 124");

    if mesh.normals.len() == mesh.vertex_count {
        let n_flat: Vec<String> = mesh
            .normals
            .iter()
            .flat_map(|n| [format!("{:.5}", n[0]), format!("{:.5}", n[1]), format!("{:.5}", n[2])])
            .collect();
        let _ = writeln!(out, "\t\tLayerElementNormal: 0 {{");
        let _ = writeln!(out, "\t\t\tVersion: 101");
        let _ = writeln!(out, "\t\t\tName: \"\"");
        let _ = writeln!(out, "\t\t\tMappingInformationType: \"ByVertice\"");
        let _ = writeln!(out, "\t\t\tReferenceInformationType: \"Direct\"");
        let _ = writeln!(out, "\t\t\tNormals: *{} {{", n_flat.len());
        write_fbx_array(&mut out, &n_flat, "\t\t\t\t");
        let _ = writeln!(out, "\t\t\t}}");
        let _ = writeln!(out, "\t\t}}");
    }

    if mesh.uvs.len() == mesh.vertex_count {
        let uv_flat: Vec<String> = mesh
            .uvs
            .iter()
            .flat_map(|u| [format!("{:.5}", u[0]), format!("{:.5}", u[1])])
            .collect();
        let _ = writeln!(out, "\t\tLayerElementUV: 0 {{");
        let _ = writeln!(out, "\t\t\tVersion: 101");
        let _ = writeln!(out, "\t\t\tName: \"UVMap\"");
        let _ = writeln!(out, "\t\t\tMappingInformationType: \"ByVertice\"");
        let _ = writeln!(out, "\t\t\tReferenceInformationType: \"Direct\"");
        let _ = writeln!(out, "\t\t\tUV: *{} {{", uv_flat.len());
        write_fbx_array(&mut out, &uv_flat, "\t\t\t\t");
        let _ = writeln!(out, "\t\t\t}}");
        let _ = writeln!(out, "\t\t}}");
    }

    if mesh.colors.len() == mesh.vertex_count {
        let c_flat: Vec<String> = mesh
            .colors
            .iter()
            .flat_map(|c| {
                [
                    format!("{:.4}", c[0]),
                    format!("{:.4}", c[1]),
                    format!("{:.4}", c[2]),
                    format!("{:.4}", c[3]),
                ]
            })
            .collect();
        let _ = writeln!(out, "\t\tLayerElementColor: 0 {{");
        let _ = writeln!(out, "\t\t\tVersion: 101");
        let _ = writeln!(out, "\t\t\tName: \"Col\"");
        let _ = writeln!(out, "\t\t\tMappingInformationType: \"ByVertice\"");
        let _ = writeln!(out, "\t\t\tReferenceInformationType: \"Direct\"");
        let _ = writeln!(out, "\t\t\tColors: *{} {{", c_flat.len());
        write_fbx_array(&mut out, &c_flat, "\t\t\t\t");
        let _ = writeln!(out, "\t\t\t}}");
        let _ = writeln!(out, "\t\t}}");
    }

    let _ = writeln!(out, "\t\tLayer: 0 {{");
    let _ = writeln!(out, "\t\t\tVersion: 100");
    if mesh.normals.len() == mesh.vertex_count {
        let _ = writeln!(out, "\t\t\tLayerElement:  {{");
        let _ = writeln!(out, "\t\t\t\tType: \"LayerElementNormal\"");
        let _ = writeln!(out, "\t\t\t\tTypedIndex: 0");
        let _ = writeln!(out, "\t\t\t}}");
    }
    if mesh.uvs.len() == mesh.vertex_count {
        let _ = writeln!(out, "\t\t\tLayerElement:  {{");
        let _ = writeln!(out, "\t\t\t\tType: \"LayerElementUV\"");
        let _ = writeln!(out, "\t\t\t\tTypedIndex: 0");
        let _ = writeln!(out, "\t\t\t}}");
    }
    if mesh.colors.len() == mesh.vertex_count {
        let _ = writeln!(out, "\t\t\tLayerElement:  {{");
        let _ = writeln!(out, "\t\t\t\tType: \"LayerElementColor\"");
        let _ = writeln!(out, "\t\t\t\tTypedIndex: 0");
        let _ = writeln!(out, "\t\t\t}}");
    }
    let _ = writeln!(out, "\t\t}}");
    let _ = writeln!(out, "\t}}");

    let _ = writeln!(out, "\tModel: 100002, \"Model::{clean}\", \"Mesh\" {{");
    let _ = writeln!(out, "\t\tVersion: 232");
    let _ = writeln!(out, "\t\tProperties70:  {{");
    let _ = writeln!(out, "\t\t\tP: \"ScalingMax\", \"Vector3D\", \"Vector\", \"\",0,0,0");
    let _ = writeln!(out, "\t\t\tP: \"DefaultAttributeIndex\", \"int\", \"Integer\", \"\",0");
    let _ = writeln!(out, "\t\t\tP: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",0,0,0");
    let _ = writeln!(out, "\t\t\tP: \"Lcl Rotation\", \"Lcl Rotation\", \"\", \"A\",0,0,0");
    let _ = writeln!(out, "\t\t\tP: \"Lcl Scaling\", \"Lcl Scaling\", \"\", \"A\",1,1,1");
    let _ = writeln!(out, "\t\t}}");
    let _ = writeln!(out, "\t\tShading: T");
    let _ = writeln!(out, "\t\tCulling: \"CullingOff\"");
    let _ = writeln!(out, "\t}}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "Connections:  {{");
    let _ = writeln!(out, "\tC: \"OO\",100002,0");
    let _ = writeln!(out, "\tC: \"OO\",100001,100002");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "Takes:  {{");
    let _ = writeln!(out, "\tCurrent: \"\"");
    let _ = writeln!(out, "}}");
    out
}

fn skip_blend_shapes(r: &mut BinaryReader<'_>, unity_major: u32) -> Result<(), String> {
    // vertices (vector<BlendShapeVertex>, 40 bytes each)
    let v_count = r.read_i32()?;
    if v_count < 0 || v_count > 5_000_000 {
        return Err("invalid blendshape vertices count".into());
    }
    r.skip((v_count as usize) * 40)?;

    // shapes (vector<MeshBlendShape>)
    let s_count = r.read_i32()?;
    if s_count < 0 || s_count > 10_000 {
        return Err("invalid blendshape shapes count".into());
    }
    r.skip((s_count as usize) * 12)?; // firstVertex, vertexCount, hasNormals, hasTangents + pad

    // channels (vector<MeshBlendShapeChannel>)
    let c_count = r.read_i32()?;
    if c_count < 0 || c_count > 10_000 {
        return Err("invalid blendshape channels count".into());
    }
    for _ in 0..c_count {
        let _name = r.read_aligned_string()?;
        r.skip(12)?; // nameHash, frameIndex, frameCount
    }

    // fullWeights (vector<float>)
    let w_count = r.read_i32()?;
    if w_count < 0 || w_count > 100_000 {
        return Err("invalid blendshape fullWeights count".into());
    }
    r.skip((w_count as usize) * 4)?;
    let _ = unity_major;
    Ok(())
}

fn try_read_stream_data(
    r: &mut BinaryReader<'_>,
    unity_major: u32,
    resolver: ResourceResolver<'_>,
) -> Option<Vec<u8>> {
    // Scan from near the end of the Mesh object for a plausible StreamingInfo (path ending in .resS)
    let rem = r.remaining();
    if rem < 16 {
        return None;
    }
    let start_pos = r.pos();
    let max_back = rem.min(512);
    let tail_start = r.len() - max_back;
    for pos in (start_pos.max(tail_start)..r.len().saturating_sub(16)).rev() {
        if r.seek(pos).is_err() {
            continue;
        }
        let offset = if unity_major >= 2020 {
            r.read_u64().ok()?
        } else {
            r.read_u32().ok()? as u64
        };
        let size = r.read_u32().ok()? as u64;
        if size == 0 || size > 512 * 1024 * 1024 {
            continue;
        }
        if let Ok(path) = r.read_aligned_string() {
            if path.ends_with(".resS") || path.ends_with(".resource") {
                if let Some(bytes) = resolver(&path, offset, size) {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

fn vertex_format_size(fmt: u8, unity_major: u32) -> usize {
    if unity_major >= 2019 {
        // Unity 2019+ VertexAttributeFormat:
        // 0=Float32, 1=Float16, 2=UNorm8, 3=SNorm8, 4=UNorm16, 5=SNorm16,
        // 6=UInt8, 7=SInt8, 8=UInt16, 9=SInt16, 10=UInt32, 11=SInt32
        match fmt {
            0 | 10 | 11 => 4,
            1 | 4 | 5 | 8 | 9 => 2,
            2 | 3 | 6 | 7 => 1,
            _ => 4,
        }
    } else {
        match fmt {
            0 => 4, // Float
            1 => 2, // Float16
            2 => 1, // Color (4xUInt8)
            3 => 1, // UByte
            4 => 4, // UInt32
            _ => 4,
        }
    }
}

fn read_vec4_attr(
    data: &[u8],
    offset: usize,
    fmt: u8,
    unity_major: u32,
) -> Option<[f32; 4]> {
    let mut out = [1.0f32; 4];
    for i in 0..4 {
        out[i] = if unity_major >= 2019 {
            match fmt {
                0 => read_f32_le(data, offset + i * 4)?,
                1 => f16_to_f32(read_u16_le(data, offset + i * 2)?),
                2 => (*data.get(offset + i)? as f32) / 255.0,
                3 => ((*data.get(offset + i)? as i8) as f32 / 127.0).clamp(-1.0, 1.0),
                4 => (read_u16_le(data, offset + i * 2)? as f32) / 65535.0,
                5 => (read_i16_le(data, offset + i * 2)? as f32 / 32767.0).clamp(-1.0, 1.0),
                _ => return None,
            }
        } else {
            match fmt {
                0 => read_f32_le(data, offset + i * 4)?,
                1 => f16_to_f32(read_u16_le(data, offset + i * 2)?),
                _ => return None,
            }
        };
        if !out[i].is_finite() {
            out[i] = 1.0;
        }
    }
    Some(out)
}

fn read_vec_attr(
    data: &[u8],
    offset: usize,
    fmt: u8,
    count: usize,
    unity_major: u32,
) -> Option<[f32; 3]> {
    let mut out = [0.0f32; 3];
    for i in 0..count.min(3) {
        out[i] = if unity_major >= 2019 {
            match fmt {
                0 => read_f32_le(data, offset + i * 4)?,
                1 => f16_to_f32(read_u16_le(data, offset + i * 2)?),
                2 => (*data.get(offset + i)? as f32) / 255.0,
                3 => ((*data.get(offset + i)? as i8) as f32 / 127.0).clamp(-1.0, 1.0),
                4 => (read_u16_le(data, offset + i * 2)? as f32) / 65535.0,
                5 => (read_i16_le(data, offset + i * 2)? as f32 / 32767.0).clamp(-1.0, 1.0),
                _ => return None,
            }
        } else {
            match fmt {
                0 => read_f32_le(data, offset + i * 4)?,
                1 => f16_to_f32(read_u16_le(data, offset + i * 2)?),
                _ => return None,
            }
        };
        if !out[i].is_finite() {
            out[i] = 0.0;
        }
    }
    Some(out)
}

fn read_index(buf: &[u8], offset: usize, index_format: i32) -> Option<u32> {
    if index_format == 1 {
        let b = buf.get(offset..offset + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    } else {
        let b = buf.get(offset..offset + 2)?;
        Some(u16::from_le_bytes([b[0], b[1]]) as u32)
    }
}

fn write_fbx_array(out: &mut String, items: &[String], indent: &str) {
    const MAX_LINE: usize = 120;
    let mut line_len = 0usize;
    let _ = write!(out, "{indent}a: ");
    line_len += indent.len() + 3;
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
            line_len += 1;
            if line_len + item.len() > MAX_LINE {
                out.push('\n');
                out.push_str(indent);
                line_len = indent.len();
            }
        }
        out.push_str(item);
        line_len += item.len();
    }
    out.push('\n');
}

fn sanitize_obj_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if s.is_empty() { "mesh".into() } else { s }
}
