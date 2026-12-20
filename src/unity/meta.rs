use std::fs;
use std::path::Path;

use crate::models::{BuildInfo, Language, RecoveredSceneInfo, RecoveryStats, ScriptingBackend};

/// Deterministic 32-hex-character Unity GUID derived from a path string.
pub fn deterministic_guid(key: &str) -> String {
    // Two independent FNV-1a 64-bit passes with distinct salts -> 128-bit hex GUID
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for (i, b) in key.bytes().enumerate() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 ^= (b as u64).wrapping_add(i as u64);
        h2 = h2.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    format!("{h1:016x}{h2:016x}")
}

/// Writes a complete Unity 6 `ModelImporter` `.meta` file that pins `fileID: 4300000`
/// to `mesh_name` via `internalIDToNameTable`, so every `.prefab` resolves its Mesh cleanly!
pub fn write_model_meta(asset_path: &Path, guid_key: &str, mesh_name: &str) -> Result<(), String> {
    let meta_path = format!("{}.meta", asset_path.display());
    let guid = deterministic_guid(guid_key);
    let clean_mesh: String = mesh_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let table = if clean_mesh.is_empty() {
        "  internalIDToNameTable: []".to_string()
    } else {
        format!("  internalIDToNameTable:\n  - first:\n      43: 4300000\n    second: {clean_mesh}")
    };
    let content = format!(
r#"fileFormatVersion: 2
guid: {guid}
ModelImporter:
  serializedVersion: 25
{table}
  externalObjects: {{}}
  materials:
    materialImportMode: 2
    materialName: 0
    materialSearch: 1
    materialLocation: 1
  animations:
    legacyGenerateAnimations: 4
    bakeSimulation: 0
    resampleCurves: 1
    optimizeGameObjects: 0
    motionNodeName: 
    rigImportErrors: 
    rigImportWarnings: 
    animationImportErrors: 
    animationImportWarnings: 
    animationRetargetingWarnings: 
    animationDoRetargetingWarnings: 0
    importAnimatedCustomProperties: 0
    importConstraints: 0
    animationCompression: 1
    animationRotationError: 0.5
    animationPositionError: 0.5
    animationScaleError: 0.5
    animationWrapMode: 0
    extraExposedTransformPaths: []
    extraUserProperties: []
    clipAnimations: []
    isReadable: 0
  meshes:
    lODScreenPercentages: []
    globalScale: 1
    meshCompression: 0
    addColliders: 0
    useSRGBMaterialColor: 1
    importVisibility: 1
    importBlendShapes: 1
    importCameras: 0
    importLights: 0
    swapUVChannels: 0
    generateSecondaryUV: 0
    useFileUnits: 1
    keepQuads: 0
    weldVertices: 1
    preserveHierarchy: 0
    skinWeightsMode: 0
    maxBonesPerVertex: 4
    minBoneWeight: 0.001
    meshOptimizationFlags: -1
    indexFormat: 0
    secondaryUVAngleDistortion: 8
    secondaryUVAreaDistortion: 15.000001
    secondaryUVHardAngle: 88
    secondaryUVPackMargin: 4
    useFileScale: 1
  tangentSpace:
    normalSmoothAngle: 60
    normalImportMode: 0
    tangentImportMode: 3
    normalCalculationMode: 4
    legacyComputeAllNormalsFromSmoothingGroupsWhenMeshHasBlendShapes: 0
    blendShapeNormalImportMode: 1
    normalSmoothingSource: 0
  referencedClips: []
  importAnimation: 0
  copyAvatar: 0
  humanDescription:
    serializedVersion: 3
    human: []
    skeleton: []
    armTwist: 0.5
    foreArmTwist: 0.5
    upperLegTwist: 0.5
    legTwist: 0.5
    armStretch: 0.05
    legStretch: 0.05
    feetSpacing: 0
    globalScale: 1
    rootMotionBoneName: 
    hasTranslationDoF: 0
    hasExtraRoot: 0
    skeletonHasParents: 1
  lastHumanDescriptionAvatarSource: {{instanceID: 0}}
  animationType: 0
  humanoidOversampling: 1
  additionalBone: 0
  userData: 
  assetBundleName: 
  assetBundleVariant: 
"#
    );
    fs::write(&meta_path, content).map_err(|e| format!("failed to write model meta {meta_path}: {e}"))
}

pub fn write_asset_meta(asset_path: &Path, guid_key: &str) -> Result<(), String> {
    let meta_path = format!("{}.meta", asset_path.display());
    let ext = asset_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let guid = deterministic_guid(guid_key);

    match ext.as_str() {
        "obj" | "fbx" => return write_model_meta(asset_path, guid_key, ""),
        _ => {}
    }
    let content = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "tga" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  internalIDToNameTable: []\n  externalObjects: {{}}\n  serializedVersion: 12\n  mipmapLimitGroupName: \n  pSDRemoveMatte: 0\n  isReadable: 1\n  alphaIsTransparency: 1\n  textureType: 0\n"
        ),
        "wav" | "ogg" | "mp3" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nAudioImporter:\n  externalObjects: {{}}\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n"
        ),
        "cs" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nMonoImporter:\n  externalObjects: {{}}\n  serializedVersion: 2\n  defaultReferences: []\n  executionOrder: 0\n  icon: {{instanceID: 0}}\n"
        ),
        "mat" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nNativeFormatImporter:\n  externalObjects: {{}}\n  mainObjectFileID: 2100000\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ),
        "anim" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nNativeFormatImporter:\n  externalObjects: {{}}\n  mainObjectFileID: 7400000\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ),
        "prefab" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nPrefabImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ),
        "shader" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nShaderImporter:\n  externalObjects: {{}}\n  defaultTextures: []\n  nonModifiableTextures: []\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ),
        "unity" => format!(
            "fileFormatVersion: 2\nguid: {guid}\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ),
        _ => format!(
            "fileFormatVersion: 2\nguid: {guid}\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ),
    };

    fs::write(&meta_path, content).map_err(|e| format!("failed to write meta {meta_path}: {e}"))
}

/// Writes a valid editable starter Unity Scene (`.unity`) YAML file matching `EditorBuildSettings.asset`.
#[allow(dead_code)]
pub fn write_scene_yaml(
    scene_path: &Path,
    scene_guid_key: &str,
    game_objects: &[String],
) -> Result<(), String> {
    let mut y = String::from(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!29 &1\nOcclusionCullingSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_SceneGUID: 00000000000000000000000000000000\n--- !u!104 &2\nRenderSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 10\n  m_Fog: 0\n--- !u!157 &3\nLightmapSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 13\n",
    );
    // Include up to 200 recovered GameObject placeholders (root transforms)
    for (idx, go_name) in game_objects.iter().take(200).enumerate() {
        let go_id = 1000 + idx * 2;
        let tr_id = go_id + 1;
        let clean = escape_yaml(go_name);
        y.push_str(&format!(
            "--- !u!1 &{go_id}\nGameObject:\n  m_ObjectHideFlags: 0\n  m_Component:\n  - component: {{fileID: {tr_id}}}\n  m_Layer: 0\n  m_Name: {clean}\n  m_IsActive: 1\n--- !u!4 &{tr_id}\nTransform:\n  m_ObjectHideFlags: 0\n  m_GameObject: {{fileID: {go_id}}}\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n  m_LocalPosition: {{x: 0, y: 0, z: 0}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_Children: []\n  m_Father: {{fileID: 0}}\n"
        ));
    }
    fs::write(scene_path, y).map_err(|e| format!("failed to write scene {}: {e}", scene_path.display()))?;
    write_asset_meta(scene_path, scene_guid_key)
}

pub fn write_folder_meta(folder_path: &Path, guid_key: &str) -> Result<(), String> {
    let meta_path = format!("{}.meta", folder_path.display());
    if Path::new(&meta_path).exists() {
        return Ok(());
    }
    let guid = deterministic_guid(guid_key);
    let content = format!(
        "fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
    );
    fs::write(&meta_path, content).map_err(|e| format!("failed to write folder meta: {e}"))
}

/// Removes empty subdirectories inside `Assets/` and ensures every remaining file and
/// folder has a valid Unity `.meta` file (matching a clean project like `MonKey`).
pub fn finalize_assets_directory(assets_dir: &Path) -> usize {
    use walkdir::WalkDir;

    // 1. Remove empty directories bottom-up (keep Assets/ itself)
    let mut dirs: Vec<std::path::PathBuf> = WalkDir::new(assets_dir)
        .min_depth(1)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_dir())
        .map(|e| e.path().to_path_buf())
        .collect();
    dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for d in dirs {
        if let Ok(mut rd) = fs::read_dir(&d) {
            if rd.next().is_none() {
                let _ = fs::remove_dir(&d);
                let meta_path = format!("{}.meta", d.display());
                let _ = fs::remove_file(meta_path);
            }
        }
    }

    // 2. Ensure every file and subfolder inside Assets/ has a .meta file (never overwrite existing ones!)
    let mut created = 0usize;
    for entry in WalkDir::new(assets_dir).min_depth(1).into_iter().flatten() {
        let path = entry.path();
        let is_meta = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("meta"))
            .unwrap_or(false);
        if is_meta {
            continue;
        }
        let meta_path = format!("{}.meta", path.display());
        if Path::new(&meta_path).exists() {
            continue;
        }
        let rel = path
            .strip_prefix(assets_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let res = if entry.file_type().is_dir() {
            write_folder_meta(path, &format!("folder:{rel}"))
        } else {
            write_asset_meta(path, &format!("file:{rel}"))
        };
        if res.is_ok() {
            created += 1;
        }
    }
    created
}

/// Generates a complete Unity `ProjectSettings/` suite and smart `Packages/manifest.json`
/// (auto-detecting modules & packages from `*_Data/ScriptingAssemblies.json` when available).
pub fn scaffold_unity_project(
    output_dir: &Path,
    info: &BuildInfo,
    scenes: &[RecoveredSceneInfo],
) -> Result<(), String> {
    let ps_dir = output_dir.join("ProjectSettings");
    let pkg_dir = output_dir.join("Packages");
    fs::create_dir_all(&ps_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&pkg_dir).map_err(|e| e.to_string())?;

    let unity_ver = if info.unity_version == "Unknown" || info.unity_version.is_empty() {
        "2022.3.0f1"
    } else {
        info.unity_version.as_str()
    };

    fs::write(
        ps_dir.join("ProjectVersion.txt"),
        format!("m_EditorVersion: {unity_ver}\nm_EditorVersionWithRevision: {unity_ver}\n"),
    )
    .map_err(|e| e.to_string())?;

    let company = escape_yaml(&info.company_name);
    let product = escape_yaml(&info.product_name);
    fs::write(
        ps_dir.join("ProjectSettings.asset"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 26\n  productGUID: {}\n  companyName: {company}\n  productName: {product}\n  bundleVersion: 1.0\n  defaultScreenWidth: 1920\n  defaultScreenHeight: 1080\n  runInBackground: 1\n  resizableWindow: 1\n  colorSpace: 1\n",
            deterministic_guid(&format!("project:{}", info.product_name))
        ),
    )
    .map_err(|e| e.to_string())?;

    let mut build_scenes = String::from(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_Scenes:\n",
    );
    for sc in scenes {
        let g = deterministic_guid(&format!("scene:{}", sc.source_file));
        build_scenes.push_str(&format!(
            "  - enabled: 1\n    path: Assets/Scenes/{}.unity\n    guid: {g}\n",
            sanitize_filename(&sc.name)
        ));
    }
    fs::write(ps_dir.join("EditorBuildSettings.asset"), build_scenes)
        .map_err(|e| e.to_string())?;

    // Standard ProjectSettings files matching a clean Unity project (reference: MonKey)
    let _ = fs::write(
        ps_dir.join("EditorSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!159 &1\nEditorSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 16\n  m_SerializationMode: 2\n  m_LineEndingsForNewScripts: 0\n  m_DefaultBehaviorMode: 0\n  m_AssetPipelineMode: 1\n  m_EnterPlayModeOptionsEnabled: 1\n  m_EnterPlayModeOptions: 1\n",
    );
    let _ = fs::write(
        ps_dir.join("VersionControlSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!890905787 &1\nVersionControlSettings:\n  m_ObjectHideFlags: 0\n  m_Mode: Visible Meta Files\n  m_CollabEditorSettings:\n    inProgressEnabled: 1\n",
    );
    let _ = fs::write(
        ps_dir.join("TimeManager.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!5 &1\nTimeManager:\n  m_ObjectHideFlags: 0\n  Fixed Timestep: 0.02\n  Maximum Allowed Timestep: 0.33333334\n  m_TimeScale: 1\n  Maximum Particle Timestep: 0.03\n",
    );
    let _ = fs::write(
        ps_dir.join("AudioManager.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!11 &1\nAudioManager:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_Volume: 1\n  Rolloff Scale: 1\n  Doppler Factor: 1\n  Default Speaker Mode: 2\n  m_SampleRate: 0\n  m_DSPBufferSize: 1024\n  m_VirtualVoiceCount: 512\n  m_RealVoiceCount: 32\n  m_DisableAudio: 0\n  m_VirtualizeEffects: 1\n",
    );
    let _ = fs::write(
        ps_dir.join("TagManager.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  serializedVersion: 2\n  tags: []\n  layers:\n  - Default\n  - TransparentFX\n  - Ignore Raycast\n  - \n  - Water\n  - UI\n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  m_SortingLayers:\n  - name: Default\n    uniqueID: 0\n    locked: 0\n  m_RenderingLayers:\n  - Default\n  - Light Layer 1\n  - Light Layer 2\n  - Light Layer 3\n  - Light Layer 4\n  - Light Layer 5\n  - Light Layer 6\n  - Light Layer 7\n",
    );
    let matrix = "f".repeat(256);
    let _ = fs::write(
        ps_dir.join("DynamicsManager.asset"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!55 &1\nPhysicsManager:\n  m_ObjectHideFlags: 0\n  serializedVersion: 23\n  m_Gravity: {{x: 0, y: -9.81, z: 0}}\n  m_DefaultMaterial: {{fileID: 0}}\n  m_BounceThreshold: 2\n  m_DefaultMaxDepenetrationVelocity: 10\n  m_SleepThreshold: 0.005\n  m_DefaultContactOffset: 0.01\n  m_DefaultSolverIterations: 6\n  m_DefaultSolverVelocityIterations: 1\n  m_QueriesHitBackfaces: 0\n  m_QueriesHitTriggers: 1\n  m_LayerCollisionMatrix: {{_typeName: unsigned int, _data: {matrix}}}\n"
        ),
    );
    let _ = fs::write(
        ps_dir.join("Physics2DSettings.asset"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!19 &1\nPhysics2DSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 4\n  m_Gravity: {{x: 0, y: -9.81}}\n  m_DefaultMaterial: {{fileID: 0}}\n  m_VelocityIterations: 8\n  m_PositionIterations: 3\n  m_LayerCollisionMatrix: {matrix}\n"
        ),
    );
    let _ = fs::write(
        ps_dir.join("QualitySettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!47 &1\nQualitySettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 5\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - serializedVersion: 4\n    name: Low\n    pixelLightCount: 1\n    shadows: 1\n    antiAliasing: 0\n  - serializedVersion: 4\n    name: Medium\n    pixelLightCount: 2\n    shadows: 2\n    antiAliasing: 2\n  - serializedVersion: 4\n    name: High\n    pixelLightCount: 4\n    shadows: 2\n    antiAliasing: 4\n",
    );
    let _ = fs::write(
        ps_dir.join("GraphicsSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!30 &1\nGraphicsSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 16\n  m_CustomRenderPipeline: {fileID: 0}\n",
    );
    let _ = fs::write(
        ps_dir.join("ClusterInputManager.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!236 &1\nClusterInputManager:\n  m_ObjectHideFlags: 0\n  m_Inputs: []\n",
    );

    // Build smart Packages/manifest.json using ScriptingAssemblies.json when present
    let manifest_json = build_smart_manifest(info);
    fs::write(pkg_dir.join("manifest.json"), manifest_json).map_err(|e| e.to_string())?;
    Ok(())
}

fn build_smart_manifest(info: &BuildInfo) -> String {
    use std::collections::BTreeMap;

    let mut deps: BTreeMap<String, String> = BTreeMap::new();
    // Baseline core modules
    for m in [
        "com.unity.modules.animation",
        "com.unity.modules.audio",
        "com.unity.modules.imageconversion",
        "com.unity.modules.imgui",
        "com.unity.modules.jsonserialize",
        "com.unity.modules.particlesystem",
        "com.unity.modules.physics",
        "com.unity.modules.physics2d",
        "com.unity.modules.terrain",
        "com.unity.modules.terrainphysics",
        "com.unity.modules.ui",
        "com.unity.modules.uielements",
        "com.unity.modules.unitywebrequest",
    ] {
        deps.insert(m.to_string(), "1.0.0".to_string());
    }
    deps.insert("com.unity.ugui".to_string(), "2.0.0".to_string());

    // Inspect *_Data/ScriptingAssemblies.json for exact modules & packages used by the build!
    let sa_path = info.data_dir.join("ScriptingAssemblies.json");
    if let Ok(text) = fs::read_to_string(&sa_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(names) = val.get("names").and_then(|v| v.as_array()) {
                for item in names {
                    let Some(dll) = item.as_str() else { continue };
                    let low = dll.to_ascii_lowercase();
                    // Map UnityEngine.<Name>Module.dll -> com.unity.modules.<name>
                    if let Some(rest) = low.strip_prefix("unityengine.") {
                        if let Some(mod_name) = rest.strip_suffix("module.dll") {
                            let pkg = format!("com.unity.modules.{mod_name}");
                            if known_unity_module(&pkg) {
                                deps.insert(pkg, "1.0.0".to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let root = serde_json::json!({ "dependencies": deps });
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn known_unity_module(pkg: &str) -> bool {
    matches!(
        pkg,
        "com.unity.modules.accessibility"
            | "com.unity.modules.adaptiveperformance"
            | "com.unity.modules.ai"
            | "com.unity.modules.androidjni"
            | "com.unity.modules.animation"
            | "com.unity.modules.assetbundle"
            | "com.unity.modules.audio"
            | "com.unity.modules.cloth"
            | "com.unity.modules.director"
            | "com.unity.modules.imageconversion"
            | "com.unity.modules.imgui"
            | "com.unity.modules.jsonserialize"
            | "com.unity.modules.particlesystem"
            | "com.unity.modules.physics"
            | "com.unity.modules.physics2d"
            | "com.unity.modules.screencapture"
            | "com.unity.modules.terrain"
            | "com.unity.modules.terrainphysics"
            | "com.unity.modules.tilemap"
            | "com.unity.modules.ui"
            | "com.unity.modules.uielements"
            | "com.unity.modules.umbra"
            | "com.unity.modules.unityanalytics"
            | "com.unity.modules.unitywebrequest"
            | "com.unity.modules.unitywebrequestassetbundle"
            | "com.unity.modules.unitywebrequestaudio"
            | "com.unity.modules.unitywebrequesttexture"
            | "com.unity.modules.unitywebrequestwww"
            | "com.unity.modules.vehicles"
            | "com.unity.modules.video"
            | "com.unity.modules.wind"
            | "com.unity.modules.xr"
    )
}

pub fn write_recovery_report(
    output_dir: &Path,
    info: &BuildInfo,
    stats: &RecoveryStats,
    scenes: &[RecoveredSceneInfo],
    lang: Language,
    used_ilspy: bool,
    log_file: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    let report_path = output_dir.join("RECOVERY_REPORT.md");
    let backend_str = match info.backend {
        ScriptingBackend::Mono => "Mono (.NET)",
        ScriptingBackend::Il2Cpp => "IL2CPP (Native)",
        ScriptingBackend::Unknown => "Unknown",
    };

    let scene_list = if scenes.is_empty() {
        "- (none detected)".to_string()
    } else {
        scenes
            .iter()
            .map(|s| {
                format!(
                    "- **{}** (`{}`) — {} objects, {} GameObjects",
                    s.name,
                    s.source_file,
                    s.object_count,
                    s.game_objects.len()
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let log_name = log_file
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| format!("Logs/{n}"))
        .unwrap_or_else(|| "Logs/recovery_log.log".to_string());

    let script_note = match info.backend {
        ScriptingBackend::Mono if used_ilspy => match lang {
            Language::Hu => "A Mono DLL-ek teljes C# visszafordítása megtörtént a helyi `ilspycmd` segítségével (`Assets/Scripts/`).",
            Language::En => "Mono DLLs were decompiled into full C# projects using locally installed `ilspycmd` (`Assets/Scripts/`).",
        },
        ScriptingBackend::Mono => match lang {
            Language::Hu => "A beépített Rust ECMA-335 elemző C# API vázfájlokat (stub) generált. Teljes függvénytörzsekhez telepítsd az `ilspycmd` eszközt (`dotnet tool install -g ilspycmd`), majd futtasd újra.",
            Language::En => "Built-in Rust ECMA-335 parser generated C# API stub files. To recover full method bodies, install `ilspycmd` (`dotnet tool install -g ilspycmd`) and run again.",
        },
        ScriptingBackend::Il2Cpp => match lang {
            Language::Hu => "IL2CPP build: a C# kód natív gépi kódra lett fordítva. A `global-metadata.dat` alapján osztály-/metódus-leltár (`Recovered_Metadata/il2cpp_metadata.json`) és vázfájlok készültek.",
            Language::En => "IL2CPP build: C# code was compiled to native machine code. Class/method inventories (`Recovered_Metadata/il2cpp_metadata.json`) and header stubs were extracted from unencrypted `global-metadata.dat`.",
        },
        ScriptingBackend::Unknown => match lang {
            Language::Hu => "Nem sikerült egyértelműen azonosítani a szkript motort.",
            Language::En => "Could not conclusively identify the scripting backend.",
        },
    };

    let rp_str = info.render_pipeline.short_label();
    let rp_note = match info.render_pipeline {
        crate::models::RenderPipeline::Urp | crate::models::RenderPipeline::Hdrp => match lang {
            Language::Hu => format!(
                "Az eredeti build **{rp_str}** pipeline-t használt. A projekt biztonságos, magenta-mentes megnyitása érdekében a beépített/{rp_str} shaderekhez kötött materialok alapértelmezetten a `Standard` shaderre állnak vissza (`m_CustomRenderPipeline: {{fileID: 0}}`). Ha vissza szeretnéd kapcsolni a {rp_str}-t, telepítsd a Package Managerből a megfelelő render pipeline csomagot és rendeld hozzá a GraphicsSettings-ben."
            ),
            Language::En => format!(
                "The original build used **{rp_str}**. To open cleanly without solid magenta errors, materials pointing to built-in/{rp_str} shaders fall back to `Standard` (`m_CustomRenderPipeline: {{fileID: 0}}`). To switch back to {rp_str}, install the pipeline package via Package Manager and assign a pipeline asset in Graphics Settings."
            ),
        },
        crate::models::RenderPipeline::BuiltIn => match lang {
            Language::Hu => "Built-in Render Pipeline — a materialok közvetlenül a `Standard` és kinyert ShaderLab shaderekhez kapcsolódnak.".to_string(),
            Language::En => "Built-in Render Pipeline — materials link directly to `Standard` and recovered ShaderLab shaders.".to_string(),
        },
        crate::models::RenderPipeline::Unknown => match lang {
            Language::Hu => "A Render Pipeline nem volt egyértelműen azonosítható; a biztonságos megnyitáshoz Built-in `Standard` fallback aktív.".to_string(),
            Language::En => "Render pipeline could not be conclusively detected; using Built-in `Standard` fallback for safe opening.".to_string(),
        },
    };

    let md = match lang {
        Language::Hu => format!(
            "# UnityBP — Visszaállítási Riport\n\n\
            *Készítette: Titusz&AG*\n\n\
            ## Észlelt Build Adatok\n\
            - **Projekt:** {}\n\
            - **Cég:** {}\n\
            - **Unity verzió:** `{}`\n\
            - **Szkript motor:** {}\n\
            - **Render pipeline:** {}\n\
            - **Platform:** {}\n\
            - **Forrás mappa:** `{}`\n\
            - **Naplófájl:** `{}`\n\n\
            ## Render Pipeline Megjegyzés\n\
            {}\n\n\
            ## Összegzés\n\
            | Elem | Darab |\n\
            |---|---:|\n\
            | Feldolgozott SerializedFile | {} |\n\
            | Feldolgozott UnityFS bundle | {} |\n\
            | Kinyert textúrák (PNG) | {} |\n\
            | Kinyert 3D modellek (OBJ / FBX) | {} / {} |\n\
            | Kinyert hangok | {} |\n\
            | Szövegek & Shaderek (.shader) | {} / {} |\n\
            | Materialok (.mat) | {} |\n\
            | Prefabok (.prefab) | {} |\n\
            | Animációk (.anim) | {} |\n\
            | Terrain heightmapek | {} |\n\
            | Szkript fájlok | {} |\n\
            | JSON metaadatok | {} |\n\
            | StreamingAssets fájlok | {} |\n\
            | Kihagyott elemek | {} |\n\
            | Figyelmeztetések | {} |\n\
            | Hibák | {} |\n\
            | Futásidő | {:.2} s |\n\n\
            ## Szkript Visszaállítás\n\
            {}\n\n\
            ## Észlelt Jelenetek\n\
            {}\n\n\
            ## Megnyitás Unity Editorban\n\
            1. Nyisd meg a **Unity Hub**-ot, telepítsd a `{}` verziót.\n\
            2. **Add** → **Add project from disk** → válaszd ki ezt a mappát.\n\
            3. Ellenőrizd az `Assets/` mappát és a `{}` naplót az esetleges kézi pótlást igénylő fájlokért.\n",
            info.product_name,
            info.company_name,
            info.unity_version,
            backend_str,
            rp_str,
            info.target_platform,
            info.root_dir.display(),
            log_name,
            rp_note,
            stats.serialized_parsed,
            stats.bundles_parsed,
            stats.textures_exported,
            stats.meshes_exported,
            stats.fbx_exported,
            stats.audio_exported,
            stats.text_exported,
            stats.shaders_exported,
            stats.materials_exported,
            stats.prefabs_exported,
            stats.animations_exported,
            stats.terrains_exported,
            stats.scripts_exported,
            stats.metadata_exported,
            stats.streaming_files_copied,
            stats.skipped_items,
            stats.warnings,
            stats.errors,
            stats.elapsed_secs,
            script_note,
            scene_list,
            info.unity_version,
            log_name,
        ),
        Language::En => format!(
            "# UnityBP — Recovery Report\n\n\
            *Created by: Titusz&AG*\n\n\
            ## Detected Build Details\n\
            - **Project:** {}\n\
            - **Company:** {}\n\
            - **Unity Version:** `{}`\n\
            - **Scripting Backend:** {}\n\
            - **Render Pipeline:** {}\n\
            - **Platform:** {}\n\
            - **Source Folder:** `{}`\n\
            - **Log File:** `{}`\n\n\
            ## Render Pipeline Notes\n\
            {}\n\n\
            ## Summary\n\
            | Metric | Count |\n\
            |---|---:|\n\
            | Serialized files parsed | {} |\n\
            | UnityFS bundles parsed | {} |\n\
            | Textures exported (PNG) | {} |\n\
            | Meshes exported (OBJ / FBX) | {} / {} |\n\
            | Audio clips exported | {} |\n\
            | Text & Shaders (.shader) | {} / {} |\n\
            | Materials (.mat) | {} |\n\
            | Prefabs (.prefab) | {} |\n\
            | Animations (.anim) | {} |\n\
            | Terrain heightmaps | {} |\n\
            | Script files written | {} |\n\
            | Metadata JSON dumps | {} |\n\
            | StreamingAssets copied | {} |\n\
            | Skipped items | {} |\n\
            | Warnings | {} |\n\
            | Errors | {} |\n\
            | Elapsed time | {:.2} s |\n\n\
            ## Script Recovery Notes\n\
            {}\n\n\
            ## Detected Scenes\n\
            {}\n\n\
            ## Opening in Unity Editor\n\
            1. Open **Unity Hub** and install Unity `{}`.\n\
            2. Click **Add** → **Add project from disk** and select this output folder.\n\
            3. Inspect `Assets/` and `{}` for any warnings or assets needing manual cleanup.\n",
            info.product_name,
            info.company_name,
            info.unity_version,
            backend_str,
            rp_str,
            info.target_platform,
            info.root_dir.display(),
            log_name,
            rp_note,
            stats.serialized_parsed,
            stats.bundles_parsed,
            stats.textures_exported,
            stats.meshes_exported,
            stats.fbx_exported,
            stats.audio_exported,
            stats.text_exported,
            stats.shaders_exported,
            stats.materials_exported,
            stats.prefabs_exported,
            stats.animations_exported,
            stats.terrains_exported,
            stats.scripts_exported,
            stats.metadata_exported,
            stats.streaming_files_copied,
            stats.skipped_items,
            stats.warnings,
            stats.errors,
            stats.elapsed_secs,
            script_note,
            scene_list,
            info.unity_version,
            log_name,
        ),
    };

    fs::write(&report_path, md).map_err(|e| format!("failed to write report: {e}"))?;
    Ok(report_path)
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "asset".into()
    } else if trimmed.len() > 120 {
        trimmed[..120].to_string()
    } else {
        trimmed.to_string()
    }
}

fn escape_yaml(s: &str) -> String {
    s.replace('\n', " ").replace('\r', "")
}
