pub mod audio;
pub mod bundle;
pub mod fsb5;
pub mod il2cpp;
pub mod mesh;
pub mod meta;
pub mod mono;
pub mod scene_assets;
pub mod serialized;
pub mod sprite_anim;
pub mod texture;

use std::fs;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::models::{BuildInfo, RenderPipeline, ScriptingBackend};

pub fn class_id_name(class_id: i32) -> &'static str {
    match class_id {
        1 => "GameObject",
        4 => "Transform",
        20 => "Camera",
        21 => "Material",
        23 => "MeshRenderer",
        28 => "Texture2D",
        33 => "MeshFilter",
        43 => "Mesh",
        48 => "Shader",
        49 => "TextAsset",
        54 => "Rigidbody",
        64 => "MeshCollider",
        65 => "BoxCollider",
        74 => "AnimationClip",
        81 => "AudioListener",
        82 => "AudioSource",
        83 => "AudioClip",
        90 => "Avatar",
        91 => "AnimatorController",
        95 => "Animator",
        104 => "RenderSettings",
        108 => "Light",
        114 => "MonoBehaviour",
        115 => "MonoScript",
        128 => "Font",
        129 => "PlayerSettings",
        135 => "SphereCollider",
        136 => "CapsuleCollider",
        137 => "SkinnedMeshRenderer",
        141 => "BuildSettings",
        142 => "AssetBundle",
        150 => "PreloadData",
        157 => "LightmapSettings",
        196 => "NavMeshSettings",
        213 => "Sprite",
        222 => "CanvasRenderer",
        223 => "Canvas",
        224 => "RectTransform",
        _ => "UnityObject",
    }
}

pub fn parse_unity_version(ver: &str) -> (u32, u32) {
    let mut parts = ver.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(2021);
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(3);
    (major, minor)
}

/// Scans a Unity build root folder (or directly a `*_Data` folder) and collects build metadata.
pub fn scan_build_folder(input: &Path) -> Result<BuildInfo, String> {
    if !input.exists() || !input.is_dir() {
        return Err("Selected path does not exist or is not a folder.".into());
    }

    let (root_dir, data_dir) = locate_data_dir(input).ok_or_else(|| {
        "No Unity *_Data folder found inside the selected directory.".to_string()
    })?;

    let mut warnings = Vec::new();
    let mut total_size_bytes = 0u64;
    let mut serialized_files = Vec::new();
    let mut bundle_files = Vec::new();
    let mut resource_files = Vec::new();
    let mut managed_dlls = Vec::new();
    let mut scene_files = Vec::new();

    for entry in WalkDir::new(&data_dir).follow_links(false).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path().to_path_buf();
        let meta = entry.metadata().ok();
        let size = meta.map(|m| m.len()).unwrap_or(0);
        total_size_bytes = total_size_bytes.saturating_add(size);

        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if ext == "ress" || ext == "resource" {
            resource_files.push(path);
            continue;
        }

        if ext == "dll"
            && path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("Managed"))
                .unwrap_or(false)
        {
            managed_dlls.push(path);
            continue;
        }

        if ext == "unity3d" || ext == "bundle" || ext == "assetbundle" || file_name == "data.unity3d"
        {
            bundle_files.push(path);
            continue;
        }

        let is_level = file_name.starts_with("level")
            && file_name[5..].chars().all(|c| c.is_ascii_digit())
            && file_name.len() > 5;
        if is_level {
            scene_files.push(path.clone());
            serialized_files.push(path);
            continue;
        }

        if ext == "assets"
            || file_name == "globalgamemanagers"
            || file_name == "maindata"
            || file_name == "unity_builtin_extra"
        {
            serialized_files.push(path);
        }
    }

    // Read app.info (CompanyName\nProductName)
    let mut company_name = String::from("Unknown Company");
    let mut product_name = root_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("RecoveredUnityProject")
        .to_string();
    let app_info_path = data_dir.join("app.info");
    if let Ok(text) = fs::read_to_string(&app_info_path) {
        let mut lines = text.lines().map(str::trim);
        if let Some(c) = lines.next().filter(|s| !s.is_empty()) {
            company_name = c.to_string();
        }
        if let Some(p) = lines.next().filter(|s| !s.is_empty()) {
            product_name = p.to_string();
        }
    }

    // Detect Unity version & target platform from first parseable serialized file or bundle
    let mut unity_version = String::from("Unknown");
    let mut target_platform = String::from("Unknown");

    let mut version_candidates = serialized_files.clone();
    version_candidates.sort_by_key(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "globalgamemanagers" {
            0
        } else if name == "level0" {
            1
        } else if name == "sharedassets0.assets" {
            2
        } else {
            3
        }
    });

    for cand in version_candidates.iter().take(6) {
        if let Ok(bytes) = fs::read(cand) {
            if let Ok(sf) = serialized::SerializedFile::parse(bytes) {
                if !sf.unity_version.is_empty() && sf.unity_version != "0.0.0" {
                    unity_version = sf.unity_version;
                    target_platform = serialized::platform_name(sf.target_platform);
                    break;
                }
            }
        }
    }
    if unity_version == "Unknown" || target_platform == "Unknown" {
        for cand in bundle_files.iter().take(3) {
            if let Ok(bytes) = fs::read(cand) {
                if let Ok(b) = bundle::parse_unityfs(&bytes) {
                    if unity_version == "Unknown" && !b.unity_revision.is_empty() {
                        unity_version = b.unity_revision;
                    }
                    if target_platform == "Unknown" {
                        for node in b.nodes {
                            if serialized::looks_like_serialized_file(&node.data) {
                                if let Ok(sf) = serialized::SerializedFile::parse(node.data) {
                                    if sf.target_platform != 0 {
                                        target_platform = serialized::platform_name(sf.target_platform);
                                        if unity_version == "Unknown" && !sf.unity_version.is_empty() {
                                            unity_version = sf.unity_version;
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if unity_version != "Unknown" && target_platform != "Unknown" {
                break;
            }
        }
    }

    // Check IL2CPP vs Mono
    let il2cpp_meta_candidate = data_dir
        .join("il2cpp_data")
        .join("Metadata")
        .join("global-metadata.dat");
    let il2cpp_metadata = if il2cpp_meta_candidate.exists() {
        Some(il2cpp_meta_candidate)
    } else {
        None
    };

    let game_asm_candidate = root_dir.join("GameAssembly.dll");
    let il2cpp_game_assembly = if game_asm_candidate.exists() {
        Some(game_asm_candidate)
    } else {
        None
    };

    let backend = if !managed_dlls.is_empty() {
        ScriptingBackend::Mono
    } else if il2cpp_metadata.is_some() || il2cpp_game_assembly.is_some() {
        ScriptingBackend::Il2Cpp
    } else {
        warnings.push("Neither Managed/*.dll nor il2cpp_data found.".into());
        ScriptingBackend::Unknown
    };

    let sa = data_dir.join("StreamingAssets");
    let streaming_assets_dir = if sa.is_dir() { Some(sa) } else { None };

    serialized_files.sort();
    bundle_files.sort();
    resource_files.sort();
    managed_dlls.sort();
    scene_files.sort();

    let ilspycmd_path = mono::find_ilspycmd();
    let render_pipeline = detect_render_pipeline(&data_dir);

    Ok(BuildInfo {
        root_dir,
        data_dir,
        company_name,
        product_name,
        unity_version,
        backend,
        render_pipeline,
        target_platform,
        total_size_bytes,
        serialized_files,
        bundle_files,
        resource_files,
        managed_dlls,
        il2cpp_metadata,
        il2cpp_game_assembly,
        streaming_assets_dir,
        scene_files,
        ilspycmd_path,
        warnings,
    })
}

fn locate_data_dir(input: &Path) -> Option<(PathBuf, PathBuf)> {
    let dir_name = input
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if dir_name.ends_with("_data") || dir_name == "data" {
        let root = input.parent().unwrap_or(input).to_path_buf();
        return Some((root, input.to_path_buf()));
    }

    // Look directly inside root for *_Data
    if let Ok(entries) = fs::read_dir(input) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.to_ascii_lowercase().ends_with("_data") {
                        return Some((input.to_path_buf(), p));
                    }
                }
            }
        }
    }

    // Also support Unity Android/extracted apk layout (assets/bin/Data)
    let android_data = input.join("assets").join("bin").join("Data");
    if android_data.is_dir() {
        return Some((input.to_path_buf(), android_data));
    }

    // Fallback: folder directly containing globalgamemanagers / data.unity3d / sharedassets0.assets
    if input.join("globalgamemanagers").exists()
        || input.join("data.unity3d").exists()
        || input.join("sharedassets0.assets").exists()
    {
        let root = input.parent().unwrap_or(input).to_path_buf();
        return Some((root, input.to_path_buf()));
    }

    None
}

/// Detects the Unity build's render pipeline (URP / HDRP / Built-in) from `ScriptingAssemblies.json`
/// and `Managed/` DLL filenames when available.
pub fn detect_render_pipeline(data_dir: &Path) -> RenderPipeline {
    let sa_path = data_dir.join("ScriptingAssemblies.json");
    if let Ok(text) = fs::read_to_string(&sa_path) {
        let low = text.to_ascii_lowercase();
        if low.contains("unity.renderpipelines.highdefinition") {
            return RenderPipeline::Hdrp;
        }
        if low.contains("unity.renderpipelines.universal") {
            return RenderPipeline::Urp;
        }
        return RenderPipeline::BuiltIn;
    }

    let managed = data_dir.join("Managed");
    if managed.is_dir() {
        let mut saw_any = false;
        if let Ok(entries) = fs::read_dir(&managed) {
            for e in entries.flatten() {
                saw_any = true;
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if n.contains("renderpipelines.highdefinition") {
                    return RenderPipeline::Hdrp;
                }
                if n.contains("renderpipelines.universal") {
                    return RenderPipeline::Urp;
                }
            }
        }
        if saw_any {
            return RenderPipeline::BuiltIn;
        }
    }

    RenderPipeline::Unknown
}
