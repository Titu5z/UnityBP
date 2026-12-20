#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod binary;
mod i18n;
mod logger;
mod models;
mod pipeline;
mod unity;
mod updater;

use std::fs;
use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily, ViewportBuilder};

use crate::app::UnityRecoverApp;

fn configure_system_fonts(ctx: &eframe::egui::Context) {
    let mut fonts = FontDefinitions::default();

    // Load Windows system fonts so Hungarian characters (ő, ű, Ő, Ű) render crisply
    // without embedding extra font files inside the single executable.
    let prop_candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    for path in prop_candidates {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert("sys_ui".into(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "sys_ui".into());
            break;
        }
    }

    let mono_candidates = [
        r"C:\Windows\Fonts\consola.ttf",
        r"C:\Windows\Fonts\lucon.ttf",
    ];
    for path in mono_candidates {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert("sys_mono".into(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "sys_mono".into());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

fn load_app_icon() -> Option<eframe::egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(eframe::egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let mut viewport = ViewportBuilder::default()
        .with_title("UnityBP")
        .with_inner_size([960.0, 780.0])
        .with_min_inner_size([760.0, 620.0])
        .with_drag_and_drop(true);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "UnityBP",
        options,
        Box::new(|cc| {
            configure_system_fonts(&cc.egui_ctx);
            Ok(Box::new(UnityRecoverApp::new(cc)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use crate::binary::{f16_to_f32, BinaryReader};
    use crate::unity::audio::extract_audio_clip;
    use crate::unity::bundle::{is_unityfs, parse_unityfs};
    use crate::unity::il2cpp::parse_il2cpp_metadata;
    use crate::unity::mesh::extract_mesh_obj;
    use crate::unity::meta::deterministic_guid;
    use crate::unity::serialized::SerializedFile;
    use crate::unity::texture::extract_texture2d;

    fn write_aligned_string(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as i32).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
        while buf.len() % 4 != 0 {
            buf.push(0);
        }
    }

    #[test]
    fn binary_reader_and_f16() {
        let mut raw = Vec::new();
        raw.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        write_aligned_string(&mut raw, "Hello");
        let mut r = BinaryReader::new(&raw, false);
        assert_eq!(r.read_u32().unwrap(), 0x1234_5678);
        assert_eq!(r.read_aligned_string().unwrap(), "Hello");
        assert_eq!(r.remaining(), 0);

        assert!((f16_to_f32(0x3C00) - 1.0).abs() < 1e-6);
        assert!((f16_to_f32(0xC100) - (-2.5)).abs() < 1e-6);
        assert_eq!(f16_to_f32(0x0000), 0.0);
    }

    #[test]
    fn unityfs_uncompressed_roundtrip() {
        let payload = b"UNITY_NODE_CONTENT";
        let mut blocks_info = Vec::new();
        blocks_info.extend_from_slice(&[0u8; 16]); // hash
        blocks_info.extend_from_slice(&1u32.to_be_bytes()); // 1 block
        blocks_info.extend_from_slice(&(payload.len() as u32).to_be_bytes()); // uncompressed
        blocks_info.extend_from_slice(&(payload.len() as u32).to_be_bytes()); // compressed
        blocks_info.extend_from_slice(&0u16.to_be_bytes()); // flags: uncompressed
        blocks_info.extend_from_slice(&1u32.to_be_bytes()); // 1 node
        blocks_info.extend_from_slice(&0u64.to_be_bytes()); // offset
        blocks_info.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // size
        blocks_info.extend_from_slice(&0u32.to_be_bytes()); // flags
        blocks_info.extend_from_slice(b"test.bin\0");

        let mut file = Vec::new();
        file.extend_from_slice(b"UnityFS\0");
        file.extend_from_slice(&7u32.to_be_bytes()); // version 7
        file.extend_from_slice(b"5.x.x\0");
        file.extend_from_slice(b"2022.3.10f1\0");
        let size_pos = file.len();
        file.extend_from_slice(&0u64.to_be_bytes()); // placeholder total_size
        file.extend_from_slice(&(blocks_info.len() as u32).to_be_bytes());
        file.extend_from_slice(&(blocks_info.len() as u32).to_be_bytes());
        file.extend_from_slice(&0u32.to_be_bytes()); // flags: None, inline info
        while file.len() % 16 != 0 {
            file.push(0);
        }
        file.extend_from_slice(&blocks_info);
        file.extend_from_slice(payload);
        let total = file.len() as u64;
        file[size_pos..size_pos + 8].copy_from_slice(&total.to_be_bytes());

        assert!(is_unityfs(&file));
        let parsed = parse_unityfs(&file).expect("UnityFS parse failed");
        assert_eq!(parsed.unity_revision, "2022.3.10f1");
        assert_eq!(parsed.nodes.len(), 1);
        assert_eq!(parsed.nodes[0].path, "test.bin");
        assert_eq!(parsed.nodes[0].data, payload);
    }

    #[test]
    fn serialized_file_v17_text_asset() {
        // Build object payload (TextAsset ClassID 49)
        let mut obj = Vec::new();
        write_aligned_string(&mut obj, "Greeting");
        write_aligned_string(&mut obj, "Szia Unity!");

        // Build metadata section (LE)
        let mut meta = Vec::new();
        meta.extend_from_slice(b"2021.3.1f1\0"); // unityVersion
        meta.extend_from_slice(&19i32.to_le_bytes()); // targetPlatform: Win64
        meta.push(0); // enableTypeTree = false
        meta.extend_from_slice(&1i32.to_le_bytes()); // 1 type
        meta.extend_from_slice(&49i32.to_le_bytes()); // classID = TextAsset
        meta.push(0); // isStrippedType
        meta.extend_from_slice(&(-1i16).to_le_bytes()); // scriptTypeIndex
        meta.extend_from_slice(&[0u8; 16]); // oldTypeHash
        meta.extend_from_slice(&1i32.to_le_bytes()); // 1 object
        while meta.len() % 4 != 0 {
            meta.push(0);
        }
        meta.extend_from_slice(&1i64.to_le_bytes()); // pathID
        meta.extend_from_slice(&0u32.to_le_bytes()); // byteStart
        meta.extend_from_slice(&(obj.len() as u32).to_le_bytes()); // byteSize
        meta.extend_from_slice(&0i32.to_le_bytes()); // typeID = 0
        meta.extend_from_slice(&0i32.to_le_bytes()); // scriptCount
        meta.extend_from_slice(&0i32.to_le_bytes()); // extCount

        let header_size = 20usize;
        let data_offset = header_size + meta.len();
        let file_size = data_offset + obj.len();

        let mut file = Vec::new();
        file.extend_from_slice(&(meta.len() as u32).to_be_bytes());
        file.extend_from_slice(&(file_size as u32).to_be_bytes());
        file.extend_from_slice(&17u32.to_be_bytes()); // version 17
        file.extend_from_slice(&(data_offset as u32).to_be_bytes());
        file.push(0); // LE
        file.extend_from_slice(&[0u8; 3]);
        file.extend_from_slice(&meta);
        file.extend_from_slice(&obj);

        let sf = SerializedFile::parse(file).expect("SerializedFile parse failed");
        assert_eq!(sf.unity_version, "2021.3.1f1");
        assert_eq!(sf.objects.len(), 1);
        assert_eq!(sf.objects[0].class_id, 49);
        assert_eq!(sf.try_read_object_name(&sf.objects[0]).as_deref(), Some("Greeting"));
    }

    #[test]
    fn texture2d_rgba32_and_flip() {
        let mut obj = Vec::new();
        write_aligned_string(&mut obj, "Check2x2");
        obj.extend_from_slice(&0i32.to_le_bytes()); // m_ForcedFallbackFormat
        obj.push(0); // m_DownscaleFallback
        obj.push(0); // m_IsAlphaChannelOptional (2020.2+)
        while obj.len() % 4 != 0 {
            obj.push(0);
        }
        obj.extend_from_slice(&2i32.to_le_bytes()); // width
        obj.extend_from_slice(&2i32.to_le_bytes()); // height
        obj.extend_from_slice(&16i32.to_le_bytes()); // completeImageSize
        obj.extend_from_slice(&0i32.to_le_bytes()); // mipsStripped
        obj.extend_from_slice(&4i32.to_le_bytes()); // RGBA32
        obj.extend_from_slice(&1i32.to_le_bytes()); // mipCount
        obj.push(1); // isReadable
        obj.push(0); // isPreprocessed
        obj.push(0); // ignoreMipmapLimit
        while obj.len() % 4 != 0 {
            obj.push(0);
        }
        obj.extend_from_slice(&0i32.to_le_bytes()); // m_MipmapLimitGroupName = "" (2022.2+)
        obj.push(0); // streamingMipmaps
        while obj.len() % 4 != 0 {
            obj.push(0);
        }
        obj.extend_from_slice(&0i32.to_le_bytes()); // streamingMipmapsPriority
        obj.extend_from_slice(&1i32.to_le_bytes()); // imageCount
        obj.extend_from_slice(&2i32.to_le_bytes()); // textureDimension
        obj.extend_from_slice(&1i32.to_le_bytes()); // filterMode
        obj.extend_from_slice(&1i32.to_le_bytes()); // aniso
        obj.extend_from_slice(&0.0f32.to_le_bytes()); // mipBias
        obj.extend_from_slice(&0i32.to_le_bytes()); // wrapU
        obj.extend_from_slice(&0i32.to_le_bytes()); // wrapV
        obj.extend_from_slice(&0i32.to_le_bytes()); // wrapW
        obj.extend_from_slice(&0i32.to_le_bytes()); // lightmapFormat
        obj.extend_from_slice(&1i32.to_le_bytes()); // colorSpace
        obj.extend_from_slice(&0i32.to_le_bytes()); // platformBlob len
        obj.extend_from_slice(&16i32.to_le_bytes()); // image data size
        // Bottom row red, top row blue
        obj.extend_from_slice(&[
            255, 0, 0, 255, 255, 0, 0, 255,
            0, 0, 255, 255, 0, 0, 255, 255,
        ]);

        let resolver = |_: &str, _: u64, _: u64| None;
        let tex = extract_texture2d(&obj, false, 2022, 3, &resolver).expect("texture decode failed");
        assert_eq!(tex.name, "Check2x2");
        assert_eq!(tex.width, 2);
        assert_eq!(tex.height, 2);
        // After vertical flip, top row should be blue
        assert_eq!(&tex.rgba[0..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn mesh_obj_triangle_export() {
        let mut obj = Vec::new();
        write_aligned_string(&mut obj, "Tri");
        // 1 submesh
        obj.extend_from_slice(&1i32.to_le_bytes());
        obj.extend_from_slice(&0u32.to_le_bytes()); // firstByte
        obj.extend_from_slice(&3u32.to_le_bytes()); // indexCount
        obj.extend_from_slice(&0i32.to_le_bytes()); // topology: triangles
        obj.extend_from_slice(&0u32.to_le_bytes()); // baseVertex
        obj.extend_from_slice(&0u32.to_le_bytes()); // firstVertex
        obj.extend_from_slice(&3u32.to_le_bytes()); // vertexCount
        obj.extend_from_slice(&[0u8; 24]); // localAABB
        // BlendShapes (all empty)
        obj.extend_from_slice(&0i32.to_le_bytes()); // vertices
        obj.extend_from_slice(&0i32.to_le_bytes()); // shapes
        obj.extend_from_slice(&0i32.to_le_bytes()); // channels
        obj.extend_from_slice(&0i32.to_le_bytes()); // fullWeights
        // bindPose, boneNameHashes, rootBone, bonesAABB, variableBoneCountWeights
        obj.extend_from_slice(&0i32.to_le_bytes());
        obj.extend_from_slice(&0i32.to_le_bytes());
        obj.extend_from_slice(&0u32.to_le_bytes());
        obj.extend_from_slice(&0i32.to_le_bytes());
        obj.extend_from_slice(&0i32.to_le_bytes());
        // meshCompression + bools
        obj.extend_from_slice(&[0, 1, 0, 0]);
        // indexFormat = 0 (UInt16)
        obj.extend_from_slice(&0i32.to_le_bytes());
        // indexBuffer: 0, 1, 2
        obj.extend_from_slice(&6i32.to_le_bytes());
        for i in [0u16, 1, 2] {
            obj.extend_from_slice(&i.to_le_bytes());
        }
        while obj.len() % 4 != 0 {
            obj.push(0);
        }
        // VertexData: 3 vertices, 1 channel (pos float3)
        obj.extend_from_slice(&3u32.to_le_bytes());
        obj.extend_from_slice(&1i32.to_le_bytes());
        obj.extend_from_slice(&[0, 0, 0, 3]); // stream 0, off 0, fmt Float32, dim 3
        obj.extend_from_slice(&36i32.to_le_bytes());
        for v in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in v {
                obj.extend_from_slice(&c.to_le_bytes());
            }
        }

        let resolver = |_: &str, _: u64, _: u64| None;
        let mesh = extract_mesh_obj(&obj, false, 2022, 3, &resolver).expect("mesh decode failed");
        assert_eq!(mesh.vertex_count, 3);
        assert_eq!(mesh.triangle_count, 1);
        assert!(mesh.obj_text.contains("f 1 3 2"));
    }

    #[test]
    fn audio_pcm_wav_and_guards() {
        let mut obj = Vec::new();
        write_aligned_string(&mut obj, "Beep");
        obj.extend_from_slice(&0i32.to_le_bytes()); // loadType
        obj.extend_from_slice(&1i32.to_le_bytes()); // channels
        obj.extend_from_slice(&44100i32.to_le_bytes()); // frequency
        obj.extend_from_slice(&16i32.to_le_bytes()); // bits
        obj.extend_from_slice(&0.5f32.to_le_bytes()); // length
        obj.extend_from_slice(&[0, 0, 0, 0]); // flags + align
        obj.extend_from_slice(&0i32.to_le_bytes()); // subsound
        obj.extend_from_slice(&[1, 0, 0, 0]); // flags + align
        write_aligned_string(&mut obj, ""); // no external resource
        obj.extend_from_slice(&0u64.to_le_bytes()); // offset
        obj.extend_from_slice(&0u64.to_le_bytes()); // size
        obj.extend_from_slice(&0i32.to_le_bytes()); // compressionFormat = PCM
        obj.extend_from_slice(&[0u8; 8]); // PCM bytes

        let resolver = |_: &str, _: u64, _: u64| None;
        let clip = extract_audio_clip(&obj, false, &resolver).expect("audio decode failed");
        assert_eq!(clip.extension, "wav");
        assert!(clip.bytes.starts_with(b"RIFF"));

        let fake_meta = vec![0xAA; 512];
        assert!(parse_il2cpp_metadata(&fake_meta).is_err());

        let guid = deterministic_guid("Assets/Textures/icon.png");
        assert_eq!(guid.len(), 32);
        assert!(guid.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn fbx_and_shaderlab_and_prefab_smoke() {
        use crate::unity::mesh::render_ascii_fbx;
        use crate::unity::scene_assets::{render_shaderlab, ParsedShader, ParsedShaderProp};
        let sh = ParsedShader {
            name: "Custom/Test".into(),
            properties: vec![ParsedShaderProp {
                name: "_MainTex".into(),
                description: "Albedo".into(),
                prop_type: 4,
                def_values: [0.0; 4],
                tex_default: "white".into(),
                tex_dim: 2,
            }],
            byte_size: 128,
        };
        let sl = render_shaderlab(&sh);
        assert!(sl.contains("Shader \"Custom/Test\""));
        assert!(sl.contains("_MainTex (\"Albedo\", 2D) = \"white\" {}"));
        assert!(sl.contains("tex2D(_MainTex, IN.uv_MainTex)"));

        let fbx = render_ascii_fbx(&crate::unity::mesh::ExportedMesh {
            name: "Cube".into(),
            vertex_count: 3,
            triangle_count: 1,
            obj_text: String::new(),
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            colors: vec![[1.0, 0.0, 0.0, 1.0]; 3],
            tri_indices: vec![[0, 1, 2]],
        });
        assert!(fbx.contains("FBXVersion: 7400"));
        assert!(fbx.contains("PolygonVertexIndex: *3"));
        assert!(fbx.contains("LayerElementColor: 0"));
        assert!(fbx.contains("0,1,-3"));
        assert!(fbx.contains("\"UnitScaleFactor\", \"double\", \"Number\", \"\",1"));
        assert!(fbx.lines().all(|l| l.len() <= 140));
    }

    #[test]
    fn fsb5_guard_and_sprite_meta() {
        use crate::unity::fsb5::decode_fsb5_fast;
        assert!(decode_fsb5_fast(b"NOPE").is_err());

        let mut sp = Vec::new();
        write_aligned_string(&mut sp, "Icon");
        for v in [0.0f32, 0.0, 64.0, 64.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 100.0, 0.5, 0.5] {
            sp.extend_from_slice(&v.to_le_bytes());
        }
        sp.extend_from_slice(&1u32.to_le_bytes()); // extrude
        sp.extend_from_slice(&[0u8; 24]); // m_RenderDataKey
        sp.extend_from_slice(&0i32.to_le_bytes()); // m_AtlasTags
        sp.extend_from_slice(&0i32.to_le_bytes()); // atlas fileID
        sp.extend_from_slice(&0i64.to_le_bytes()); // atlas pathID
        sp.extend_from_slice(&0i32.to_le_bytes()); // tex fileID
        sp.extend_from_slice(&42i64.to_le_bytes()); // tex pathID
        let parsed = crate::unity::sprite_anim::parse_sprite(&sp, false, 7).expect("sprite");
        assert_eq!(parsed.name, "Icon");
        assert_eq!(parsed.rect, [0.0, 0.0, 64.0, 64.0]);
        assert_eq!(parsed.texture_path_id, 42);
    }

    #[test]
    fn semver_update_comparison() {
        use crate::updater::{is_newer_version, parse_semver};
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("1.0"), Some((1, 0, 0)));
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(is_newer_version("1.0.0", "v1.1.0"));
        assert!(is_newer_version("1.0.0", "v2.0.0"));
        assert!(!is_newer_version("1.0.0", "v1.0.0"));
        assert!(!is_newer_version("1.2.0", "v1.1.9"));
    }
}
