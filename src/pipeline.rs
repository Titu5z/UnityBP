use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Instant;

use walkdir::WalkDir;

use crate::binary::BinaryReader;
use crate::i18n::texts;
use crate::logger::RecoveryLogger;
use crate::models::{
    BuildInfo, Language, RecoveredSceneInfo, RecoveryOptions, RecoveryStats, ScriptingBackend,
    WorkerMsg,
};
use crate::unity::audio::extract_audio_clip;
use crate::unity::bundle::parse_unityfs;
use crate::unity::il2cpp::parse_il2cpp_metadata;
use crate::unity::meta::{
    deterministic_guid, finalize_assets_directory, sanitize_filename, scaffold_unity_project,
    write_asset_meta, write_model_meta, write_recovery_report,
};
use crate::unity::mono::{is_user_assembly, parse_dotnet_assembly, render_cs_stub, run_ilspycmd};
use crate::unity::scene_assets::{
    export_prefabs, parse_animator, parse_audio_source, parse_box_collider, parse_camera,
    parse_capsule_collider, parse_game_object, parse_light, parse_material, parse_mesh_collider,
    parse_mesh_filter, parse_mesh_renderer, parse_mono_behaviour, parse_rigidbody, parse_shader,
    parse_skinned_mesh_renderer, parse_sphere_collider, parse_terrain_data, parse_transform,
    render_shaderlab, save_terrain_outputs, write_full_scene_yaml, write_rich_material_yaml,
    ComponentStore, ParsedGameObject, ParsedMaterial, ParsedMeshFilter, ParsedMeshRenderer,
    ParsedTransform,
};
use crate::unity::sprite_anim::{
    decode_animation_clip, group_sprites_by_texture, parse_sprite, write_decoded_animation_yaml,
    write_texture_meta_with_sprites, ParsedSprite,
};
use crate::unity::serialized::{looks_like_serialized_file, SerializedFile};
use crate::unity::texture::{extract_texture2d, save_texture_png};
use crate::unity::mesh::{extract_mesh_obj, render_ascii_fbx};
use crate::unity::{class_id_name, parse_unity_version};

struct ResourceStore {
    disk_files: HashMap<String, PathBuf>,
    memory_files: HashMap<String, Vec<u8>>,
}

impl ResourceStore {
    fn new() -> Self {
        Self {
            disk_files: HashMap::new(),
            memory_files: HashMap::new(),
        }
    }

    fn register_disk(&mut self, path: &Path) {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            self.disk_files.insert(name.to_ascii_lowercase(), path.to_path_buf());
        }
    }

    fn register_memory(&mut self, name: &str, bytes: Vec<u8>) {
        let base = Path::new(name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(name)
            .to_ascii_lowercase();
        self.memory_files.insert(base, bytes);
    }

    fn read_slice(&self, source_path: &str, offset: u64, size: u64) -> Option<Vec<u8>> {
        if size == 0 || size > 512 * 1024 * 1024 {
            return None;
        }
        let key = Path::new(source_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(source_path)
            .to_ascii_lowercase();

        if let Some(mem) = self.memory_files.get(&key) {
            let start = offset as usize;
            let end = start.checked_add(size as usize)?;
            return mem.get(start..end).map(|s| s.to_vec());
        }

        if let Some(disk_path) = self.disk_files.get(&key) {
            let mut file = File::open(disk_path).ok()?;
            file.seek(SeekFrom::Start(offset)).ok()?;
            let mut buf = vec![0u8; size as usize];
            file.read_exact(&mut buf).ok()?;
            return Some(buf);
        }

        None
    }
}

pub fn run_recovery(
    info: BuildInfo,
    output_dir: PathBuf,
    options: RecoveryOptions,
    lang: Language,
    tx: Sender<WorkerMsg>,
    cancel: Arc<AtomicBool>,
) {
    let start_time = Instant::now();
    let t = texts(lang);
    let logger = RecoveryLogger::new(tx.clone(), &output_dir);
    let mut stats = RecoveryStats::default();
    let mut scenes: Vec<RecoveredSceneInfo> = Vec::new();
    let mut used_ilspy = false;
    let mut used_names: HashSet<String> = HashSet::new();

    let send_progress = |frac: f32, phase: &str, detail: String| {
        let _ = tx.send(WorkerMsg::Progress {
            fraction: frac.clamp(0.0, 1.0),
            phase: phase.to_string(),
            detail,
        });
    };

    let is_cancelled = || cancel.load(Ordering::Relaxed);

    send_progress(0.02, t.phase_init, output_dir.display().to_string());
    logger.info(format!(
        "=== UnityBP started: {} ({}) ===",
        info.product_name, info.unity_version
    ));
    logger.info(format!("Source: {}", info.root_dir.display()));
    logger.info(format!("Data dir: {}", info.data_dir.display()));
    logger.info(format!("Output: {}", output_dir.display()));
    logger.info(format!(
        "Platform: {} | Backend: {:?} | Pipeline: {}",
        info.target_platform,
        info.backend,
        info.render_pipeline.short_label()
    ));

    // Create output directory layout
    let assets_dir = output_dir.join("Assets");
    let tex_dir = assets_dir.join("Textures");
    let mesh_dir = assets_dir.join("Models");
    let audio_dir = assets_dir.join("Audio");
    let text_dir = assets_dir.join("TextAssets");
    let shader_dir = assets_dir.join("Shaders");
    let mat_dir = assets_dir.join("Materials");
    let prefab_dir = assets_dir.join("Prefabs");
    let anim_dir = assets_dir.join("Animations");
    let terrain_dir = assets_dir.join("Terrains");
    let scripts_dir = assets_dir.join("Scripts");
    let scenes_dir = assets_dir.join("Scenes");
    let meta_dir = output_dir.join("Recovered_Metadata");
    let dll_backup_dir = output_dir.join("Recovered_Managed_DLLs");

    for dir in [
        &assets_dir,
        &tex_dir,
        &mesh_dir,
        &audio_dir,
        &text_dir,
        &shader_dir,
        &mat_dir,
        &prefab_dir,
        &anim_dir,
        &terrain_dir,
        &scripts_dir,
        &scenes_dir,
        &meta_dir,
    ] {
        if let Err(e) = fs::create_dir_all(dir) {
            logger.error(format!("Failed to create directory {}: {e}", dir.display()));
            stats.errors += 1;
        }
    }

    // Index all on-disk .resS and .resource files
    let mut resources = ResourceStore::new();
    for rf in &info.resource_files {
        resources.register_disk(rf);
    }
    logger.info(format!(
        "Indexed {} external resource files (.resS/.resource).",
        info.resource_files.len()
    ));

    // Queue of parsed serialized files: (source_label, is_scene, SerializedFile)
    let mut parsed_files: Vec<(String, bool, SerializedFile)> = Vec::new();

    // 1. Parse UnityFS bundles
    let total_bundles = info.bundle_files.len().max(1);
    for (idx, bpath) in info.bundle_files.iter().enumerate() {
        if is_cancelled() {
            break;
        }
        let label = bpath
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bundle")
            .to_string();
        send_progress(
            0.05 + 0.20 * (idx as f32 / total_bundles as f32),
            t.phase_bundles,
            label.clone(),
        );
        match fs::read(bpath) {
            Ok(bytes) => match parse_unityfs(&bytes) {
                Ok(bundle) => {
                    stats.bundles_parsed += 1;
                    logger.ok(format!(
                        "Bundle '{label}' (UnityFS v{}, {}) -> {} inner nodes",
                        bundle.version,
                        bundle.unity_revision,
                        bundle.nodes.len()
                    ));
                    // Register inner .resS / .resource nodes first
                    for node in &bundle.nodes {
                        let low = node.path.to_ascii_lowercase();
                        if low.ends_with(".ress") || low.ends_with(".resource") {
                            resources.register_memory(&node.path, node.data.clone());
                        }
                    }
                    // Then parse inner SerializedFiles
                    for node in bundle.nodes {
                        let low = node.path.to_ascii_lowercase();
                        if low.ends_with(".ress") || low.ends_with(".resource") {
                            continue;
                        }
                        if looks_like_serialized_file(&node.data) {
                            match SerializedFile::parse(node.data) {
                                Ok(sf) => {
                                    let node_base = Path::new(&node.path)
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or(&node.path)
                                        .to_ascii_lowercase();
                                    let is_scene = node_base.starts_with("level")
                                        && node_base[5..].chars().all(|c| c.is_ascii_digit())
                                        && node_base.len() > 5;
                                    parsed_files.push((format!("{label}::{}", node.path), is_scene, sf));
                                }
                                Err(e) => {
                                    logger.skip(format!("Bundle node '{}': {e}", node.path));
                                    stats.skipped_items += 1;
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    logger.skip(format!("Bundle '{label}' skipped: {e}"));
                    stats.skipped_items += 1;
                }
            },
            Err(e) => {
                logger.warn(format!("Could not read bundle '{label}': {e}"));
                stats.warnings += 1;
            }
        }
        let _ = tx.send(WorkerMsg::Stats(stats.clone()));
    }

    // 2. Parse standalone SerializedFiles
    let total_sf = info.serialized_files.len().max(1);
    for (idx, sf_path) in info.serialized_files.iter().enumerate() {
        if is_cancelled() {
            break;
        }
        let label = sf_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("assets")
            .to_string();
        send_progress(
            0.25 + 0.15 * (idx as f32 / total_sf as f32),
            t.phase_serialized,
            label.clone(),
        );

        let is_scene = info.scene_files.contains(sf_path);
        match fs::read(sf_path) {
            Ok(bytes) => {
                // Some files without extension could actually be UnityFS
                if crate::unity::bundle::is_unityfs(&bytes) {
                    logger.info(format!("'{label}' is actually a UnityFS container; skipping duplicate scan."));
                    continue;
                }
                match SerializedFile::parse(bytes) {
                    Ok(sf) => {
                        logger.ok(format!(
                            "Parsed '{label}' (fmt v{}, Unity {}, {} objects, TypeTree: {})",
                            sf.format_version,
                            sf.unity_version,
                            sf.objects.len(),
                            sf.enable_type_tree
                        ));
                        parsed_files.push((label, is_scene, sf));
                    }
                    Err(e) => {
                        logger.skip(format!("Skipped '{label}': {e}"));
                        stats.skipped_items += 1;
                    }
                }
            }
            Err(e) => {
                logger.warn(format!("Could not read '{label}': {e}"));
                stats.warnings += 1;
            }
        }
    }

    // Pass 0: Index MonoScript (ClassID 115) across all parsed SerializedFiles for cross-file MonoBehaviour linking
    let mut monoscript_lookup: HashMap<(String, i64), (String, String, String)> = HashMap::new();
    for (label, _, sf) in &parsed_files {
        let short_key = label
            .rsplit("::")
            .next()
            .unwrap_or(label)
            .to_ascii_lowercase();
        for obj in &sf.objects {
            if obj.class_id == 115 {
                if let Some(b) = sf.object_bytes(obj) {
                    if let Some(v) = extract_monoscript_info(b, sf.big_endian) {
                        let cls = v.get("class_name").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let ns = v.get("namespace").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let asm = v.get("assembly").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        if !cls.is_empty() {
                            monoscript_lookup.insert((short_key.clone(), obj.path_id), (asm, ns, cls));
                        }
                    }
                }
            }
        }
    }

    // 3. Extract assets from all parsed SerializedFiles
    let resolver = |src: &str, off: u64, sz: u64| resources.read_slice(src, off, sz);
    let total_pf = parsed_files.len().max(1);
    let mut monoscript_inventory: Vec<serde_json::Value> = Vec::new();
    let mut material_inventory: Vec<serde_json::Value> = Vec::new();
    let mut animation_inventory: Vec<serde_json::Value> = Vec::new();

    for (pf_idx, (source_label, is_scene, sf)) in parsed_files.iter().enumerate() {
        if is_cancelled() {
            break;
        }
        stats.serialized_parsed += 1;
        let (u_maj, u_min) = parse_unity_version(if sf.unity_version.is_empty() || sf.unity_version == "0.0.0" {
            &info.unity_version
        } else {
            &sf.unity_version
        });

        send_progress(
            0.40 + 0.35 * (pf_idx as f32 / total_pf as f32),
            t.phase_serialized,
            format!("{source_label} ({} objs)", sf.objects.len()),
        );

        let mut scene_game_objects = Vec::new();
        let mut type_tree_dumps = serde_json::Map::new();

        // Per-file GUID & hierarchy maps for Pass 2 (Materials & Prefabs linking)
        let mut texture_guids: HashMap<i64, String> = HashMap::new();
        let mut texture_paths: HashMap<i64, (PathBuf, String)> = HashMap::new();
        let mut parsed_sprites: Vec<ParsedSprite> = Vec::new();
        let mut shader_guids: HashMap<i64, String> = HashMap::new();
        let mut mesh_guids: HashMap<i64, String> = HashMap::new();
        let mut audio_guids: HashMap<i64, String> = HashMap::new();
        let mut mat_guids: HashMap<i64, String> = HashMap::new();
        let mut parsed_materials: Vec<(i64, ParsedMaterial)> = Vec::new();
        let mut valid_mat_ids: HashSet<i64> = HashSet::new();
        let mut valid_mesh_ids: HashSet<i64> = HashSet::new();
        let mut game_objects: HashMap<i64, ParsedGameObject> = HashMap::new();
        let mut transforms: HashMap<i64, ParsedTransform> = HashMap::new();
        let mut mesh_filters: HashMap<i64, ParsedMeshFilter> = HashMap::new();
        let mut raw_mesh_renderers: Vec<(i64, &[u8])> = Vec::new();
        let mut raw_skinned_renderers: Vec<(i64, &[u8])> = Vec::new();
        let mut extras = ComponentStore::default();
        let collect_hier = options.extract_prefabs || *is_scene;

        // Pass 1: Extract primary assets & collect hierarchy data
        for obj in &sf.objects {
            if is_cancelled() {
                break;
            }
            let Some(obj_bytes) = sf.object_bytes(obj) else {
                continue;
            };

            match obj.class_id {
                // GameObject (for scene inventory & prefab reconstruction)
                1 => {
                    if let Ok(go) = parse_game_object(obj_bytes, sf.big_endian, obj.path_id) {
                        if *is_scene {
                            scene_game_objects.push(go.name.clone());
                        }
                        if collect_hier {
                            game_objects.insert(obj.path_id, go);
                        }
                    } else if *is_scene {
                        if let Some(go_name) = try_read_gameobject_name(obj_bytes, sf.big_endian) {
                            scene_game_objects.push(go_name);
                        }
                    }
                }
                // Transform
                4 if collect_hier => {
                    if let Ok(tr) = parse_transform(obj_bytes, sf.big_endian, obj.path_id) {
                        transforms.insert(obj.path_id, tr);
                    }
                }
                // Camera
                20 if collect_hier => {
                    if let Ok(c) = parse_camera(obj_bytes, sf.big_endian) {
                        extras.cameras.push(c);
                    }
                }
                // MeshRenderer (deferred to Pass 2 once valid_mat_ids is known)
                23 if collect_hier => {
                    raw_mesh_renderers.push((obj.path_id, obj_bytes));
                }
                // MeshFilter
                33 if collect_hier => {
                    if let Ok(mf) = parse_mesh_filter(obj_bytes, sf.big_endian, obj.path_id) {
                        mesh_filters.insert(obj.path_id, mf);
                    }
                }
                // Rigidbody
                54 if collect_hier => {
                    if let Ok(rb) = parse_rigidbody(obj_bytes, sf.big_endian) {
                        extras.rigidbodies.push(rb);
                    }
                }
                // MeshCollider
                64 if collect_hier => {
                    if let Ok(mc) = parse_mesh_collider(obj_bytes, sf.big_endian, u_maj, u_min) {
                        extras.mesh_colliders.push(mc);
                    }
                }
                // BoxCollider
                65 if collect_hier => {
                    if let Ok(bc) = parse_box_collider(obj_bytes, sf.big_endian, u_maj, u_min) {
                        extras.box_colliders.push(bc);
                    }
                }
                // AudioSource
                82 if collect_hier => {
                    if let Ok(au) = parse_audio_source(obj_bytes, sf.big_endian) {
                        extras.audio_sources.push(au);
                    }
                }
                // Animator
                95 if collect_hier => {
                    if let Ok(an) = parse_animator(obj_bytes, sf.big_endian) {
                        extras.animators.push(an);
                    }
                }
                // Light
                108 if collect_hier => {
                    if let Ok(lt) = parse_light(obj_bytes, sf.big_endian) {
                        extras.lights.push(lt);
                    }
                }
                // MonoBehaviour (attached scripts — linked to MonoScript in Pass 2)
                114 if collect_hier => {
                    if let Ok(mb) = parse_mono_behaviour(obj_bytes, sf.big_endian, obj.path_id) {
                        if mb.game_object != 0 {
                            extras.mono_behaviours.push(mb);
                        }
                    }
                }
                // SphereCollider
                135 if collect_hier => {
                    if let Ok(sc) = parse_sphere_collider(obj_bytes, sf.big_endian, u_maj, u_min) {
                        extras.sphere_colliders.push(sc);
                    }
                }
                // CapsuleCollider
                136 if collect_hier => {
                    if let Ok(cc) = parse_capsule_collider(obj_bytes, sf.big_endian, u_maj, u_min) {
                        extras.capsule_colliders.push(cc);
                    }
                }
                // SkinnedMeshRenderer (deferred to Pass 2)
                137 if collect_hier => {
                    raw_skinned_renderers.push((obj.path_id, obj_bytes));
                }
                // Material (deferred to Pass 2 once shader_guids & texture_guids are known)
                21 => {
                    if let Ok(mat) = parse_material(obj_bytes, sf.big_endian) {
                        valid_mat_ids.insert(obj.path_id);
                        if options.export_metadata_json {
                            material_inventory.push(serde_json::json!({
                                "name": mat.name,
                                "source": source_label,
                                "path_id": obj.path_id,
                                "shader_path_id": mat.shader_path_id,
                                "textures": mat.tex_envs.len(),
                                "floats": mat.floats.len(),
                                "colors": mat.colors.len()
                            }));
                        }
                        parsed_materials.push((obj.path_id, mat));
                    }
                }
                // Texture2D
                28 if options.extract_textures => {
                    match extract_texture2d(obj_bytes, sf.big_endian, u_maj, u_min, &resolver) {
                        Ok(tex) => {
                            let base = unique_name(&mut used_names, "tex", &tex.name, obj.path_id);
                            let out_path = tex_dir.join(format!("{base}.png"));
                            match save_texture_png(&tex, &out_path) {
                                Ok(()) => {
                                    let guid_key = format!("tex:{source_label}:{}", obj.path_id);
                                    if options.generate_unity_project {
                                        let _ = write_asset_meta(&out_path, &guid_key);
                                    }
                                    texture_guids.insert(obj.path_id, deterministic_guid(&guid_key));
                                    texture_paths.insert(obj.path_id, (out_path, guid_key));
                                    stats.textures_exported += 1;
                                }
                                Err(e) => {
                                    logger.warn(format!("Texture write failed: {e}"));
                                    stats.warnings += 1;
                                }
                            }
                        }
                        Err(e) => {
                            logger.skip(e);
                            stats.skipped_items += 1;
                        }
                    }
                }
                // Mesh (OBJ + optional ASCII FBX 7.4)
                43 if options.extract_meshes => {
                    match extract_mesh_obj(obj_bytes, sf.big_endian, u_maj, u_min, &resolver) {
                        Ok(mesh) => {
                            let _ = (mesh.vertex_count, mesh.triangle_count);
                            let base = unique_name(&mut used_names, "mesh", &mesh.name, obj.path_id);
                            let out_path = mesh_dir.join(format!("{base}.obj"));
                            let guid_key = format!("mesh:{source_label}:{}", obj.path_id);
                            if let Err(e) = fs::write(&out_path, &mesh.obj_text) {
                                logger.warn(format!("Mesh write failed ({}): {e}", out_path.display()));
                                stats.warnings += 1;
                            } else {
                                if options.generate_unity_project {
                                    let _ = write_model_meta(&out_path, &guid_key, &mesh.name);
                                }
                                mesh_guids.insert(obj.path_id, deterministic_guid(&guid_key));
                                valid_mesh_ids.insert(obj.path_id);
                                stats.meshes_exported += 1;
                            }
                            if options.export_fbx {
                                let fbx_path = mesh_dir.join(format!("{base}.fbx"));
                                let fbx_text = render_ascii_fbx(&mesh);
                                if fs::write(&fbx_path, fbx_text).is_ok() {
                                    if options.generate_unity_project {
                                        let _ = write_model_meta(
                                            &fbx_path,
                                            &format!("fbx:{source_label}:{}", obj.path_id),
                                            &mesh.name,
                                        );
                                    }
                                    stats.fbx_exported += 1;
                                }
                            }
                        }
                        Err(e) => {
                            logger.skip(e);
                            stats.skipped_items += 1;
                        }
                    }
                }
                // Shader (ShaderLab .shader stub with exact Properties)
                // IMPORTANT: Never emit `.shader` files that override Unity Editor's built-in UI/rendering shaders
                // (e.g. `Hidden/Internal-GUITexture`, `Hidden/BlitCopy`, `UI/Default`) or Unity's entire UI turns black!
                48 if options.extract_text_and_shaders => {
                    if let Ok(sh) = parse_shader(obj_bytes, sf.big_endian) {
                        let is_builtin_src = source_label.to_ascii_lowercase().contains("unity_builtin_extra");
                        if is_builtin_src || is_unity_editor_shader(&sh.name) {
                            stats.skipped_items += 1;
                        } else {
                            let base = unique_name(&mut used_names, "shader", &sh.name, obj.path_id);
                            let sh_path = shader_dir.join(format!("{base}.shader"));
                            let guid_key = format!("shader:{source_label}:{}", obj.path_id);
                            if fs::write(&sh_path, render_shaderlab(&sh)).is_ok() {
                                if options.generate_unity_project {
                                    let _ = write_asset_meta(&sh_path, &guid_key);
                                }
                                shader_guids.insert(obj.path_id, deterministic_guid(&guid_key));
                                stats.shaders_exported += 1;
                            }
                        }
                    }
                }
                // TextAsset
                49 if options.extract_text_and_shaders => {
                    if let Ok((name, payload)) = extract_text_asset(obj_bytes, sf.big_endian) {
                        let ext = guess_text_extension(&name, &payload);
                        let base = unique_name(&mut used_names, "txt", &name, obj.path_id);
                        let out_path = text_dir.join(format!("{base}.{ext}"));
                        if let Err(e) = fs::write(&out_path, &payload) {
                            logger.warn(format!("TextAsset write failed: {e}"));
                            stats.warnings += 1;
                        } else {
                            if options.generate_unity_project {
                                let _ = write_asset_meta(&out_path, &format!("txt:{source_label}:{}", obj.path_id));
                            }
                            stats.text_exported += 1;
                        }
                    }
                }
                // AnimationClip (StreamedClip / DenseClip / ConstantClip + GenericBindings)
                74 if options.extract_animations => {
                    if let Ok(clip) = decode_animation_clip(obj_bytes, sf.big_endian) {
                        let base = unique_name(&mut used_names, "anim", &clip.name, obj.path_id);
                        let out_path = anim_dir.join(format!("{base}.anim"));
                        if write_decoded_animation_yaml(
                            &out_path,
                            &clip,
                            &format!("anim:{source_label}:{}", obj.path_id),
                        )
                        .is_ok()
                        {
                            stats.animations_exported += 1;
                        }
                        if options.export_metadata_json
                            && (clip.streamed_keyframe_count > 0
                                || clip.dense_frame_count > 0
                                || clip.constant_curve_count > 0
                                || !clip.bindings.is_empty())
                        {
                            if let Ok(txt) = serde_json::to_string_pretty(&clip) {
                                let _ = fs::write(anim_dir.join(format!("{base}.curves.json")), txt);
                            }
                        }
                        if options.export_metadata_json {
                            animation_inventory.push(serde_json::json!({
                                "name": clip.name,
                                "source": source_label,
                                "sample_rate": clip.sample_rate,
                                "start_time": clip.start_time,
                                "stop_time": clip.stop_time,
                                "loop_time": clip.loop_time,
                                "legacy": clip.legacy,
                                "compressed": clip.compressed,
                                "streamed_curves": clip.streamed_curve_count,
                                "streamed_keyframes": clip.streamed_keyframe_count,
                                "dense_frames": clip.dense_frame_count,
                                "dense_curves": clip.dense_curve_count,
                                "constant_curves": clip.constant_curve_count,
                                "bindings": clip.bindings.len(),
                                "byte_size": clip.byte_size,
                            }));
                        }
                    }
                }
                // Sprite (for TextureImporter sprite slicing in .png.meta)
                213 if options.generate_unity_project => {
                    if let Ok(sp) = parse_sprite(obj_bytes, sf.big_endian, obj.path_id) {
                        parsed_sprites.push(sp);
                    }
                }
                // AudioClip
                83 if options.extract_audio => {
                    match extract_audio_clip(obj_bytes, sf.big_endian, &resolver) {
                        Ok(clip) => {
                            let base = unique_name(&mut used_names, "audio", &clip.name, obj.path_id);
                            let out_path = audio_dir.join(format!("{base}.{}", clip.extension));
                            if let Err(e) = fs::write(&out_path, &clip.bytes) {
                                logger.warn(format!("Audio write failed: {e}"));
                                stats.warnings += 1;
                            } else {
                                let guid_key = format!("audio:{source_label}:{}", obj.path_id);
                                if options.generate_unity_project {
                                    let _ = write_asset_meta(&out_path, &guid_key);
                                }
                                audio_guids.insert(obj.path_id, deterministic_guid(&guid_key));
                                stats.audio_exported += 1;
                            }
                        }
                        Err(e) => {
                            logger.skip(e);
                            stats.skipped_items += 1;
                        }
                    }
                }
                // MonoScript
                115 if options.export_metadata_json => {
                    if let Some(ms) = extract_monoscript_info(obj_bytes, sf.big_endian) {
                        monoscript_inventory.push(ms);
                    }
                }
                // TerrainData
                156 if options.extract_terrains => {
                    match parse_terrain_data(obj_bytes, sf.big_endian) {
                        Ok(td) => {
                            let base = unique_name(&mut used_names, "terrain", &td.name, obj.path_id);
                            if save_terrain_outputs(&td, &terrain_dir, &base).is_ok() {
                                stats.terrains_exported += 1;
                                logger.ok(format!(
                                    "Terrain '{}' ({}x{}, size {:.0}x{:.0}x{:.0})",
                                    td.name,
                                    td.heightmap_resolution,
                                    td.heightmap_resolution,
                                    td.size[0],
                                    td.size[1],
                                    td.size[2]
                                ));
                            }
                        }
                        Err(e) => {
                            logger.skip(e);
                            stats.skipped_items += 1;
                        }
                    }
                }
                _ => {
                    // Export TypeTree JSON if present (for reasonable count per file)
                    if options.export_metadata_json && sf.enable_type_tree && type_tree_dumps.len() < 120 {
                        if let Some(json_val) = sf.dump_object_json(obj) {
                            let key = format!("{}_{}", class_id_name(obj.class_id), obj.path_id);
                            type_tree_dumps.insert(key, json_val);
                        }
                    }
                }
            }
        }

        // Pass 2: Inject Sprite slicing data into Texture2D .png.meta files
        if options.generate_unity_project && !parsed_sprites.is_empty() {
            let grouped = group_sprites_by_texture(parsed_sprites);
            let mut sliced_textures = 0usize;
            for (tex_pid, sp_list) in &grouped {
                if let Some((tex_path, guid_key)) = texture_paths.get(tex_pid) {
                    if write_texture_meta_with_sprites(tex_path, guid_key, sp_list).is_ok() {
                        sliced_textures += 1;
                    }
                }
            }
            if sliced_textures > 0 {
                logger.ok(format!(
                    "Applied Sprite slicing metadata to {sliced_textures} texture .meta files from '{source_label}'."
                ));
            }
        }

        // Pass 2: Export rich Materials (linking ShaderLab & Texture2D GUIDs)
        for (mpid, mat) in &parsed_materials {
            let guid_key = format!("mat:{source_label}:{mpid}");
            mat_guids.insert(*mpid, deterministic_guid(&guid_key));
            if options.generate_unity_project {
                let base = unique_name(&mut used_names, "mat", &mat.name, *mpid);
                let out_path = mat_dir.join(format!("{base}.mat"));
                if write_rich_material_yaml(&out_path, mat, &guid_key, &shader_guids, &texture_guids).is_ok() {
                    stats.materials_exported += 1;
                }
            }
        }

        // Pass 2: Parse MeshRenderers, SkinnedMeshRenderers & reconstruct Prefab/Scene hierarchies
        let mut mesh_renderers: HashMap<i64, ParsedMeshRenderer> = HashMap::new();
        if collect_hier && !transforms.is_empty() {
            for (mr_pid, mr_bytes) in raw_mesh_renderers {
                if let Ok(mr) = parse_mesh_renderer(mr_bytes, sf.big_endian, mr_pid, &valid_mat_ids) {
                    mesh_renderers.insert(mr_pid, mr);
                }
            }
            for (smr_pid, smr_bytes) in raw_skinned_renderers {
                if let Ok(smr) = parse_skinned_mesh_renderer(
                    smr_bytes,
                    sf.big_endian,
                    smr_pid,
                    &valid_mat_ids,
                    &valid_mesh_ids,
                ) {
                    extras.skinned_mesh_renderers.push(smr);
                }
            }
        }

        let current_short = source_label
            .rsplit("::")
            .next()
            .unwrap_or(source_label)
            .to_ascii_lowercase();
        let backend_kind = info.backend;
        let script_guid_resolver = |fid: i32, pid: i64| -> Option<String> {
            let file_key = if fid == 0 {
                current_short.clone()
            } else {
                let ext = sf.externals.get((fid - 1) as usize)?;
                ext.path_name
                    .rsplit('/')
                    .next()
                    .unwrap_or(&ext.path_name)
                    .to_ascii_lowercase()
            };
            let (asm, ns, cls) = monoscript_lookup.get(&(file_key, pid))?;
            if ns.starts_with("UnityEngine")
                || ns.starts_with("System")
                || ns.starts_with("TMPro")
                || cls.is_empty()
            {
                return None;
            }
            let asm_stem = asm.strip_suffix(".dll").unwrap_or(asm);
            let key = match backend_kind {
                ScriptingBackend::Il2Cpp => format!("il2cpp_cs:{ns}.{cls}"),
                _ => format!("cs:{asm_stem}:{ns}.{cls}"),
            };
            Some(deterministic_guid(&key))
        };

        if options.extract_prefabs && !transforms.is_empty() {
            let pf_count = export_prefabs(
                &prefab_dir,
                source_label,
                &game_objects,
                &transforms,
                &mesh_filters,
                &mesh_renderers,
                &extras,
                &mesh_guids,
                &mat_guids,
                &audio_guids,
                &script_guid_resolver,
                options.generate_unity_project,
            );
            if pf_count > 0 {
                stats.prefabs_exported += pf_count;
                logger.ok(format!("Reconstructed {pf_count} prefabs from '{source_label}'."));
            }
        }

        if options.export_metadata_json && !type_tree_dumps.is_empty() {
            let safe_src = sanitize_filename(source_label);
            let out_json = meta_dir.join(format!("{safe_src}.typetree.json"));
            if let Ok(text) = serde_json::to_string_pretty(&type_tree_dumps) {
                if fs::write(&out_json, text).is_ok() {
                    stats.metadata_exported += 1;
                }
            }
        }

        if *is_scene {
            let sc_name = sanitize_filename(
                &source_label.replace("::", "_").replace('.', "_"),
            );
            scenes.push(RecoveredSceneInfo {
                name: sc_name.clone(),
                source_file: source_label.clone(),
                object_count: sf.objects.len(),
                game_objects: scene_game_objects.clone(),
            });
            stats.scenes_found += 1;

            // Write readable scene inventory JSON inside Assets/Scenes/
            let sc_report = serde_json::json!({
                "scene_source": source_label,
                "unity_version": sf.unity_version,
                "total_objects": sf.objects.len(),
                "class_breakdown": sf.class_counts().into_iter().map(|(cid, cnt)| (class_id_name(cid).to_string(), cnt)).collect::<HashMap<_, _>>(),
                "game_objects": scene_game_objects,
            });
            if let Ok(txt) = serde_json::to_string_pretty(&sc_report) {
                let p = scenes_dir.join(format!("{sc_name}.scene_inventory.json"));
                let _ = fs::write(&p, txt);
                stats.metadata_exported += 1;
            }
            if options.generate_unity_project {
                let unity_scene_path = scenes_dir.join(format!("{sc_name}.unity"));
                let _ = write_full_scene_yaml(
                    &unity_scene_path,
                    &format!("scene:{source_label}"),
                    &game_objects,
                    &transforms,
                    &mesh_filters,
                    &mesh_renderers,
                    &extras,
                    &mesh_guids,
                    &mat_guids,
                    &audio_guids,
                    &script_guid_resolver,
                );
            }
            if scene_game_objects.is_empty() {
                logger.info(format!(
                    "Scene '{sc_name}' ({source_label}) has 0 baked GameObjects (code-spawned at runtime from Resources/Prefabs)."
                ));
            }
        }

        let _ = tx.send(WorkerMsg::Stats(stats.clone()));
    }

    if options.export_metadata_json {
        if !monoscript_inventory.is_empty() {
            if let Ok(txt) = serde_json::to_string_pretty(&monoscript_inventory) {
                let _ = fs::write(meta_dir.join("monoscripts_inventory.json"), txt);
                stats.metadata_exported += 1;
            }
        }
        if !material_inventory.is_empty() {
            if let Ok(txt) = serde_json::to_string_pretty(&material_inventory) {
                let _ = fs::write(meta_dir.join("materials_inventory.json"), txt);
                stats.metadata_exported += 1;
            }
        }
        if !animation_inventory.is_empty() {
            if let Ok(txt) = serde_json::to_string_pretty(&animation_inventory) {
                let _ = fs::write(meta_dir.join("animations_inventory.json"), txt);
                stats.metadata_exported += 1;
            }
        }
    }

    // 4. Script recovery (Mono / IL2CPP)
    if !is_cancelled() && options.recover_scripts {
        send_progress(0.78, t.phase_scripts, String::new());
        match info.backend {
            ScriptingBackend::Mono => {
                if options.copy_raw_managed_dlls {
                    let _ = fs::create_dir_all(&dll_backup_dir);
                    for dll in &info.managed_dlls {
                        if let Some(fname) = dll.file_name() {
                            let _ = fs::copy(dll, dll_backup_dir.join(fname));
                        }
                    }
                    logger.info(format!(
                        "Backed up {} managed DLLs to Recovered_Managed_DLLs/.",
                        info.managed_dlls.len()
                    ));
                }

                let user_dlls: Vec<&PathBuf> = info
                    .managed_dlls
                    .iter()
                    .filter(|p| is_user_assembly(p))
                    .collect();
                logger.info(format!(
                    "Found {} user/game Mono assemblies (out of {} total DLLs).",
                    user_dlls.len(),
                    info.managed_dlls.len()
                ));

                let ilspy_opt = if options.use_ilspycmd_if_available {
                    info.ilspycmd_path.as_deref()
                } else {
                    None
                };

                for dll in user_dlls {
                    if is_cancelled() {
                        break;
                    }
                    let asm_name = dll
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Assembly");
                    let out_sub = scripts_dir.join(sanitize_filename(asm_name));

                    if let Some(ilspy) = ilspy_opt {
                        logger.info(format!("Decompiling '{asm_name}.dll' with ilspycmd..."));
                        match run_ilspycmd(ilspy, dll, &out_sub) {
                            Ok(cs_count) => {
                                used_ilspy = true;
                                stats.scripts_exported += cs_count;
                                logger.ok(format!(
                                    "ilspycmd recovered {cs_count} C# source files from '{asm_name}.dll'."
                                ));
                                continue;
                            }
                            Err(e) => {
                                logger.warn(format!(
                                    "ilspycmd failed on '{asm_name}.dll' ({e}); falling back to built-in Rust stub generator."
                                ));
                                stats.warnings += 1;
                            }
                        }
                    }

                    // Built-in pure-Rust ECMA-335 stub generator
                    match fs::read(dll).and_then(|bytes| {
                        parse_dotnet_assembly(&bytes, asm_name)
                            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                    }) {
                        Ok(asm_info) => {
                            let _ = fs::create_dir_all(&out_sub);
                            let mut count = 0usize;
                            for ty in &asm_info.types {
                                let ns_dir = if ty.namespace.is_empty() {
                                    out_sub.clone()
                                } else {
                                    let mut d = out_sub.clone();
                                    for seg in ty.namespace.split('.') {
                                        d.push(sanitize_filename(seg));
                                    }
                                    d
                                };
                                let _ = fs::create_dir_all(&ns_dir);
                                let fname = format!("{}.cs", sanitize_filename(&ty.name));
                                let fpath = ns_dir.join(fname);
                                if fs::write(&fpath, render_cs_stub(asm_name, ty)).is_ok() {
                                    if options.generate_unity_project {
                                        let _ = write_asset_meta(
                                            &fpath,
                                            &format!("cs:{asm_name}:{}.{}", ty.namespace, ty.name),
                                        );
                                    }
                                    count += 1;
                                }
                            }
                            stats.scripts_exported += count;
                            logger.ok(format!(
                                "Generated {count} C# API stubs from '{asm_name}.dll'."
                            ));
                        }
                        Err(e) => {
                            logger.skip(format!("Could not parse Mono DLL '{asm_name}.dll': {e}"));
                            stats.skipped_items += 1;
                        }
                    }
                }
                if used_ilspy {
                    logger.ok(t.mono_ilspy_note);
                } else {
                    logger.info(t.mono_stub_note);
                }
            }
            ScriptingBackend::Il2Cpp => {
                logger.warn(t.il2cpp_note);
                if let Some(meta_path) = &info.il2cpp_metadata {
                    match fs::read(meta_path) {
                        Ok(bytes) => match parse_il2cpp_metadata(&bytes) {
                            Ok(report) => {
                                logger.ok(format!(
                                    "IL2CPP metadata v{}: {} images, {} types, {} methods, {} string literals.",
                                    report.metadata_version,
                                    report.images.len(),
                                    report.type_count,
                                    report.method_count,
                                    report.string_literal_count
                                ));
                                if let Ok(txt) = serde_json::to_string_pretty(&report) {
                                    let _ = fs::write(meta_dir.join("il2cpp_metadata.json"), txt);
                                    stats.metadata_exported += 1;
                                }
                                // Write lightweight C# stub summary for non-BCL sample types
                                let stub_dir = scripts_dir.join("IL2CPP_Stubs");
                                let _ = fs::create_dir_all(&stub_dir);
                                let mut created = 0usize;
                                for ty in report.sample_types.iter().take(2500) {
                                    if ty.namespace.starts_with("System")
                                        || ty.namespace.starts_with("UnityEngine")
                                        || ty.namespace.starts_with("Mono.")
                                        || ty.namespace.starts_with("Microsoft.")
                                        || ty.namespace.starts_with("Internal.")
                                        || ty.name.starts_with("__")
                                        || ty.name.contains("StaticArrayInitTypeSize")
                                        || ty.name.contains("___Internal")
                                        || ty.name.contains('<')
                                        || ty.name.contains('>')
                                    {
                                        continue;
                                    }
                                    let clean_ns = sanitize_cs_namespace(&ty.namespace);
                                    let ns_dir = if clean_ns.is_empty() {
                                        stub_dir.clone()
                                    } else {
                                        let mut d = stub_dir.clone();
                                        for seg in clean_ns.split('.') {
                                            d.push(sanitize_filename(seg));
                                        }
                                        d
                                    };
                                    let _ = fs::create_dir_all(&ns_dir);
                                    let clean_type = sanitize_cs_ident(ty.name.split('`').next().unwrap_or(&ty.name));
                                    let p = ns_dir.join(format!("{}.cs", sanitize_filename(&clean_type)));
                                    let mut body = String::from(
                                        "// Recovered IL2CPP metadata stub (native C++ bodies cannot be auto-restored to original C#)\nusing System;\nusing UnityEngine;\n\n",
                                    );
                                    let indent = if clean_ns.is_empty() {
                                        ""
                                    } else {
                                        body.push_str(&format!("namespace {clean_ns}\n{{\n"));
                                        "    "
                                    };
                                    body.push_str(&format!("{indent}public class {clean_type}\n{indent}{{\n"));
                                    let mut used_members: HashSet<String> = HashSet::new();
                                    used_members.insert(clean_type.clone());
                                    for f in &ty.fields {
                                        let cf = sanitize_cs_ident(f);
                                        if used_members.insert(cf.clone()) {
                                            body.push_str(&format!("{indent}    public object {cf};\n"));
                                        }
                                    }
                                    if !ty.fields.is_empty() && !ty.methods.is_empty() {
                                        body.push('\n');
                                    }
                                    for m in &ty.methods {
                                        let cm = sanitize_cs_ident(m);
                                        if used_members.insert(cm.clone()) {
                                            body.push_str(&format!(
                                                "{indent}    public void {cm}() {{ /* IL2CPP native code */ }}\n"
                                            ));
                                        }
                                    }
                                    body.push_str(&format!("{indent}}}\n"));
                                    if !clean_ns.is_empty() {
                                        body.push_str("}\n");
                                    }
                                    if fs::write(&p, body).is_ok() {
                                        if options.generate_unity_project {
                                            let _ = write_asset_meta(
                                                &p,
                                                &format!("il2cpp_cs:{}.{}", ty.namespace, ty.name),
                                            );
                                        }
                                        created += 1;
                                    }
                                }
                                stats.scripts_exported += created;
                                logger.info(format!("Wrote {created} IL2CPP metadata C# stub headers."));
                            }
                            Err(e) => {
                                logger.skip(format!("IL2CPP metadata skipped: {e}"));
                                stats.skipped_items += 1;
                            }
                        },
                        Err(e) => {
                            logger.warn(format!("Failed to read global-metadata.dat: {e}"));
                            stats.warnings += 1;
                        }
                    }
                }
            }
            ScriptingBackend::Unknown => {
                logger.warn("Scripting backend unknown — skipping script recovery.");
                stats.warnings += 1;
            }
        }
    }

    // 5. Copy StreamingAssets
    if !is_cancelled() && options.copy_streaming_assets {
        if let Some(sa_src) = &info.streaming_assets_dir {
            send_progress(0.88, t.phase_streaming, String::new());
            let sa_dst = assets_dir.join("StreamingAssets");
            let mut copied = 0usize;
            for entry in WalkDir::new(sa_src).into_iter().flatten() {
                if is_cancelled() {
                    break;
                }
                if let Ok(rel) = entry.path().strip_prefix(sa_src) {
                    let target = sa_dst.join(rel);
                    if entry.file_type().is_dir() {
                        let _ = fs::create_dir_all(&target);
                    } else if entry.file_type().is_file() {
                        if let Some(parent) = target.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        if fs::copy(entry.path(), &target).is_ok() {
                            copied += 1;
                        }
                    }
                }
            }
            stats.streaming_files_copied = copied;
            logger.ok(format!("Copied {copied} files from StreamingAssets/."));
        }
    }

    // 6. Unity Project scaffolding + folder .meta + RECOVERY_REPORT.md
    let cancelled = is_cancelled();
    if options.generate_unity_project && !cancelled {
        send_progress(0.95, t.phase_project, String::new());
        let extra_metas = finalize_assets_directory(&assets_dir);
        if extra_metas > 0 {
            logger.info(format!(
                "Generated {extra_metas} missing .meta files across Assets/ and removed empty folders."
            ));
        }
        match scaffold_unity_project(&output_dir, &info, &scenes) {
            Ok(()) => logger.ok("Generated complete ProjectSettings/ suite and smart Packages/manifest.json."),
            Err(e) => {
                logger.warn(format!("Project scaffolding warning: {e}"));
                stats.warnings += 1;
            }
        }
    }

    stats.elapsed_secs = start_time.elapsed().as_secs_f64();
    let log_file = logger.log_path();
    let report_file = write_recovery_report(
        &output_dir,
        &info,
        &stats,
        &scenes,
        lang,
        used_ilspy,
        log_file.as_deref(),
    )
    .ok();

    if cancelled {
        logger.warn(format!(
            "Recovery cancelled after {:.2}s.",
            stats.elapsed_secs
        ));
    } else {
        logger.ok(format!(
            "=== Finished in {:.2}s | Textures: {} | Meshes: {} (FBX: {}) | Audio: {} | Shaders: {} | Materials: {} | Prefabs: {} | Anim: {} | Terrain: {} | Scripts: {} | Skipped: {} ===",
            stats.elapsed_secs,
            stats.textures_exported,
            stats.meshes_exported,
            stats.fbx_exported,
            stats.audio_exported,
            stats.shaders_exported,
            stats.materials_exported,
            stats.prefabs_exported,
            stats.animations_exported,
            stats.terrains_exported,
            stats.scripts_exported,
            stats.skipped_items
        ));
    }
    logger.flush();
    send_progress(1.0, t.phase_done, String::new());

    let _ = tx.send(WorkerMsg::Finished {
        success: stats.errors == 0 && !cancelled,
        cancelled,
        output_dir,
        log_file,
        report_file,
        stats,
    });
}

/// Returns `true` for Unity built-in / Editor UI / internal rendering shaders that must NEVER
/// be overwritten with a placeholder `.shader` inside `Assets/Shaders/` (otherwise Unity Editor's
/// own UI, text, blitting, and Scene View turn solid black!).
fn is_unity_editor_shader(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    if low.starts_with("hidden/internal-")
        || low.starts_with("hidden/blit")
        || low.starts_with("hidden/core")
        || low.starts_with("hidden/cube")
        || low.starts_with("hidden/video")
        || low.starts_with("hidden/compositing")
        || low.starts_with("hidden/converttexture")
        || low.starts_with("hidden/colorpyramid")
        || low.starts_with("hidden/universal")
        || low.starts_with("hidden/urp")
        || low.starts_with("hidden/ui")
        || low.starts_with("hidden/vr/")
        || low.starts_with("hidden/xr/")
        || low.starts_with("hidden/shadergraph")
        || low.starts_with("hidden/postprocess")
        || low.starts_with("hidden/terrain")
        || low.starts_with("hidden/physics")
        || low.starts_with("hidden/probe")
        || low.starts_with("hidden/skybox")
        || low.starts_with("hidden/hdr")
        || low.starts_with("hidden/textcore")
        || low.starts_with("hidden/textmeshpro")
        || low.starts_with("hidden/tmp/")
        || low.starts_with("hidden/gui")
        || low.starts_with("hidden/font")
        || low.starts_with("hidden/editor")
        || low.starts_with("hidden/debug")
        || low.starts_with("hidden/spritemask")
        || low.starts_with("hidden/hdrp")
        || low.starts_with("hidden/high definition")
        || low.starts_with("hidden/vfx")
        || low.starts_with("hidden/probuilder")
        || low.starts_with("hidden/cinemachine")
        || low.starts_with("ui/")
        || low.starts_with("gui/")
        || low.starts_with("sprites/")
        || low.starts_with("legacy shaders/")
        || low.starts_with("universal render pipeline/")
        || low.starts_with("hdrp/")
        || low.starts_with("high definition/")
        || low.starts_with("textmeshpro/")
        || low.starts_with("textcore/")
        || low.starts_with("skybox/")
        || low == "standard"
        || low.starts_with("standard ")
        || low == "error"
    {
        return true;
    }
    false
}

fn sanitize_cs_namespace(raw: &str) -> String {
    raw.split('.')
        .filter(|seg| !seg.trim().is_empty())
        .map(sanitize_cs_ident)
        .collect::<Vec<_>>()
        .join(".")
}

fn sanitize_cs_ident(raw: &str) -> String {
    let head = raw.split('`').next().unwrap_or(raw);
    let mut s: String = head
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() {
        return "Unknown".into();
    }
    if s.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        s.insert(0, '_');
    }
    const KEYWORDS: &[&str] = &[
        "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked",
        "class", "const", "continue", "decimal", "default", "delegate", "do", "double", "else",
        "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for",
        "foreach", "goto", "if", "implicit", "in", "int", "interface", "internal", "is", "lock",
        "long", "namespace", "new", "null", "object", "operator", "out", "override", "params",
        "private", "protected", "public", "readonly", "ref", "return", "sbyte", "sealed", "short",
        "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true",
        "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual",
        "void", "volatile", "while",
    ];
    if KEYWORDS.contains(&s.as_str()) {
        format!("@{s}")
    } else {
        s
    }
}

fn unique_name(used: &mut HashSet<String>, prefix: &str, raw_name: &str, path_id: i64) -> String {
    let base = sanitize_filename(if raw_name.trim().is_empty() {
        prefix
    } else {
        raw_name
    });
    let key = format!("{prefix}:{}", base.to_ascii_lowercase());
    if used.insert(key) {
        base
    } else {
        let alt = format!("{base}_{}", path_id.unsigned_abs() % 100_000);
        used.insert(format!("{prefix}:{}", alt.to_ascii_lowercase()));
        alt
    }
}

fn extract_text_asset(data: &[u8], big_endian: bool) -> Result<(String, Vec<u8>), String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;
    let len = r.read_i32()?;
    if len < 0 || (len as usize) > r.remaining() {
        return Err("invalid TextAsset script length".into());
    }
    let bytes = r.read_bytes(len as usize)?.to_vec();
    Ok((name, bytes))
}

fn guess_text_extension(name: &str, bytes: &[u8]) -> &'static str {
    let low = name.to_ascii_lowercase();
    for (suffix, ext) in [
        (".json", "json"),
        (".xml", "xml"),
        (".csv", "csv"),
        (".yaml", "yaml"),
        (".yml", "yml"),
        (".txt", "txt"),
    ] {
        if low.ends_with(suffix) {
            return ext;
        }
    }
    if let Ok(s) = std::str::from_utf8(&bytes[..bytes.len().min(512)]) {
        let tr = s.trim_start();
        if tr.starts_with('{') || tr.starts_with('[') {
            return "json";
        }
        if tr.starts_with("<?xml") || tr.starts_with('<') {
            return "xml";
        }
        return "txt";
    }
    "bytes"
}

fn try_read_gameobject_name(data: &[u8], big_endian: bool) -> Option<String> {
    // GameObject starts with m_Component array: int32 count, each element is PPtr<Component> (12 or 16 bytes)
    let mut r = BinaryReader::new(data, big_endian);
    let count = r.read_i32().ok()?;
    if count < 0 || count > 256 {
        return None;
    }
    // Try both 12-byte PPtr (fileID + pathID64) and 16-byte (classID + PPtr)
    for elem_size in [12usize, 16usize] {
        let name_off = 4 + (count as usize) * elem_size + 4; // + m_Layer (int32)
        if name_off + 4 <= data.len() {
            let mut nr = BinaryReader::new(data, big_endian);
            if nr.seek(name_off).is_ok() {
                if let Ok(name) = nr.read_aligned_string() {
                    if !name.is_empty() && name.len() <= 128 && name.chars().all(|c| !c.is_control()) {
                        return Some(name);
                    }
                }
            }
        }
    }
    None
}

fn extract_monoscript_info(data: &[u8], big_endian: bool) -> Option<serde_json::Value> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string().ok()?;
    let _exec_order = r.read_i32().ok()?;
    let _prop_hash = r.read_bytes(16).ok()?;
    let class_name = r.read_aligned_string().unwrap_or_default();
    let namespace = r.read_aligned_string().unwrap_or_default();
    let assembly_name = r.read_aligned_string().unwrap_or_default();
    Some(serde_json::json!({
        "name": name,
        "class_name": class_name,
        "namespace": namespace,
        "assembly": assembly_name,
    }))
}

#[cfg(test)]
mod tests {
    use super::is_unity_editor_shader;

    #[test]
    fn filters_unity_editor_and_font_shaders_only() {
        for s in [
            "Hidden/TextCore/Distance Field SSD",
            "Hidden/TextCore/Sprite",
            "Hidden/TMP/Internal/Editor/Distance Field SSD",
            "Hidden/Internal-GUITextureClipText",
            "Hidden/Internal-UIRDefault",
            "Hidden/UIR/ColorEffect",
            "Hidden/BlitCopy",
            "UI/Default",
            "TextMeshPro/Distance Field",
            "Standard",
        ] {
            assert!(is_unity_editor_shader(s), "should skip built-in shader: {s}");
        }
        for s in [
            "CarrotPlanet/Arc",
            "Hidden/CarrotPlanet/AmbientOcclusion",
            "Hidden/CarrotPlanet/SkyBake",
            "RecoveredShader",
            "Sheet / rails",
        ] {
            assert!(!is_unity_editor_shader(s), "should keep custom shader: {s}");
        }
    }
}
