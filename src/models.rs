use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    En,
    Hu,
}

impl Default for Language {
    fn default() -> Self {
        Self::Hu
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Ok,
    Warn,
    Skip,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Ok => "OK",
            LogLevel::Warn => "WARN",
            LogLevel::Skip => "SKIP",
            LogLevel::Error => "ERR",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptingBackend {
    Mono,
    Il2Cpp,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderPipeline {
    BuiltIn,
    Urp,
    Hdrp,
    Unknown,
}

impl RenderPipeline {
    pub fn short_label(self) -> &'static str {
        match self {
            RenderPipeline::BuiltIn => "Built-in",
            RenderPipeline::Urp => "URP",
            RenderPipeline::Hdrp => "HDRP",
            RenderPipeline::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone)]
pub struct BuildInfo {
    pub root_dir: PathBuf,
    pub data_dir: PathBuf,
    pub company_name: String,
    pub product_name: String,
    pub unity_version: String,
    pub backend: ScriptingBackend,
    pub render_pipeline: RenderPipeline,
    pub target_platform: String,
    pub total_size_bytes: u64,
    pub serialized_files: Vec<PathBuf>,
    pub bundle_files: Vec<PathBuf>,
    pub resource_files: Vec<PathBuf>,
    pub managed_dlls: Vec<PathBuf>,
    pub il2cpp_metadata: Option<PathBuf>,
    #[allow(dead_code)]
    pub il2cpp_game_assembly: Option<PathBuf>,
    pub streaming_assets_dir: Option<PathBuf>,
    pub scene_files: Vec<PathBuf>,
    pub ilspycmd_path: Option<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RecoveryOptions {
    pub extract_textures: bool,
    pub extract_meshes: bool,
    pub export_fbx: bool,
    pub extract_audio: bool,
    pub extract_text_and_shaders: bool,
    pub extract_prefabs: bool,
    pub extract_animations: bool,
    pub extract_terrains: bool,
    pub export_metadata_json: bool,
    pub recover_scripts: bool,
    pub use_ilspycmd_if_available: bool,
    pub copy_streaming_assets: bool,
    pub generate_unity_project: bool,
    pub copy_raw_managed_dlls: bool,
}

impl Default for RecoveryOptions {
    fn default() -> Self {
        Self {
            extract_textures: true,
            extract_meshes: true,
            export_fbx: true,
            extract_audio: true,
            extract_text_and_shaders: true,
            extract_prefabs: true,
            extract_animations: true,
            extract_terrains: true,
            export_metadata_json: true,
            recover_scripts: true,
            use_ilspycmd_if_available: true,
            copy_streaming_assets: true,
            generate_unity_project: true,
            copy_raw_managed_dlls: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RecoveryStats {
    pub serialized_parsed: usize,
    pub bundles_parsed: usize,
    pub textures_exported: usize,
    pub meshes_exported: usize,
    pub fbx_exported: usize,
    pub audio_exported: usize,
    pub text_exported: usize,
    pub shaders_exported: usize,
    pub materials_exported: usize,
    pub prefabs_exported: usize,
    pub animations_exported: usize,
    pub terrains_exported: usize,
    pub scripts_exported: usize,
    pub metadata_exported: usize,
    pub streaming_files_copied: usize,
    pub scenes_found: usize,
    pub skipped_items: usize,
    pub warnings: usize,
    pub errors: usize,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone)]
pub struct RecoveredSceneInfo {
    pub name: String,
    pub source_file: String,
    pub object_count: usize,
    pub game_objects: Vec<String>,
}

#[derive(Debug)]
pub enum WorkerMsg {
    Log(LogEntry),
    Progress {
        fraction: f32,
        phase: String,
        detail: String,
    },
    Stats(RecoveryStats),
    Finished {
        success: bool,
        cancelled: bool,
        output_dir: PathBuf,
        log_file: Option<PathBuf>,
        report_file: Option<PathBuf>,
        stats: RecoveryStats,
    },
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}
