use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Vec2,
};

use crate::i18n::{backend_label, texts};
use crate::models::{
    format_bytes, BuildInfo, Language, LogEntry, LogLevel, RecoveryOptions, RecoveryStats,
    RenderPipeline, ScriptingBackend, WorkerMsg,
};
use crate::pipeline::run_recovery;
use crate::unity::scan_build_folder;
use crate::updater::{
    apply_update_and_restart, check_latest_release, download_update, load_settings, save_settings,
    AppSettings, UpdateInfo, UpdateMsg, CURRENT_VERSION,
};

// Nord Color Palette (https://www.nordtheme.com)
const BG_APP: Color32 = Color32::from_rgb(46, 52, 64);        // Nord0 Polar Night
const BG_CARD: Color32 = Color32::from_rgb(59, 66, 82);       // Nord1 Polar Night
const BG_CARD_ALT: Color32 = Color32::from_rgb(52, 59, 73);   // subtle Polar Night variant
const BG_INPUT: Color32 = Color32::from_rgb(67, 76, 94);      // Nord2 Polar Night
const BORDER: Color32 = Color32::from_rgb(76, 86, 106);       // Nord3 Polar Night
const ACCENT: Color32 = Color32::from_rgb(136, 192, 208);     // Nord8 Frost Cyan
const ACCENT_BTN: Color32 = Color32::from_rgb(94, 129, 172);  // Nord10 Frost Blue
const ACCENT_HOVER: Color32 = Color32::from_rgb(143, 188, 187); // Nord7 Frost Teal
const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 239, 244); // Nord6 Snow Storm
const TEXT_MUTED: Color32 = Color32::from_rgb(216, 222, 233);   // Nord4 Snow Storm
const TEXT_DIM: Color32 = Color32::from_rgb(129, 161, 193);     // Nord9 Frost Soft
const COL_OK: Color32 = Color32::from_rgb(163, 190, 140);       // Nord14 Aurora Green
const COL_WARN: Color32 = Color32::from_rgb(235, 203, 139);     // Nord13 Aurora Yellow
const COL_SKIP: Color32 = Color32::from_rgb(208, 135, 112);     // Nord12 Aurora Orange
const COL_ERR: Color32 = Color32::from_rgb(191, 97, 106);       // Nord11 Aurora Red
const COL_INFO: Color32 = Color32::from_rgb(136, 192, 208);     // Nord8 Frost Cyan
const COL_PURPLE: Color32 = Color32::from_rgb(180, 142, 173);   // Nord15 Aurora Purple

pub struct UnityRecoverApp {
    lang: Language,
    input_path: String,
    output_path: String,
    build_info: Option<BuildInfo>,
    scan_error: Option<String>,
    options: RecoveryOptions,

    is_running: bool,
    worker_rx: Option<Receiver<WorkerMsg>>,
    cancel_flag: Arc<AtomicBool>,
    progress: f32,
    phase_text: String,
    detail_text: String,
    status_label: Option<(String, Color32)>,
    stats: RecoveryStats,

    logs: Vec<LogEntry>,
    log_filter: Option<LogLevel>,
    auto_scroll_log: bool,
    copied_until: Option<Instant>,

    last_output_dir: Option<PathBuf>,
    last_report_file: Option<PathBuf>,
    last_log_file: Option<PathBuf>,
    show_docs: bool,

    splash_started: Instant,
    show_splash: bool,
    icon_texture: Option<egui::TextureHandle>,

    settings: AppSettings,
    update_rx: Option<Receiver<UpdateMsg>>,
    update_checking: bool,
    update_downloading: bool,
    available_update: Option<UpdateInfo>,
    update_status: Option<String>,
}

impl UnityRecoverApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_minimal_theme(&cc.egui_ctx);
        let icon_texture = load_icon_texture(&cc.egui_ctx);
        let settings = load_settings();
        let mut app = Self {
            lang: settings.lang,
            input_path: String::new(),
            output_path: String::new(),
            build_info: None,
            scan_error: None,
            options: RecoveryOptions::default(),

            is_running: false,
            worker_rx: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            progress: 0.0,
            phase_text: String::new(),
            detail_text: String::new(),
            status_label: None,
            stats: RecoveryStats::default(),

            logs: Vec::new(),
            log_filter: None,
            auto_scroll_log: true,
            copied_until: None,

            last_output_dir: None,
            last_report_file: None,
            last_log_file: None,
            show_docs: false,

            splash_started: Instant::now(),
            show_splash: true,
            icon_texture,

            settings,
            update_rx: None,
            update_checking: false,
            update_downloading: false,
            available_update: None,
            update_status: None,
        };
        if app.settings.auto_check_updates {
            app.start_update_check(false);
        }
        app
    }

    fn persist_settings(&mut self) {
        self.settings.lang = self.lang;
        save_settings(&self.settings);
    }

    fn start_update_check(&mut self, verbose: bool) {
        if self.update_checking || self.update_downloading {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        self.update_checking = true;
        if verbose {
            self.push_log(
                LogLevel::Info,
                format!("Checking GitHub for UnityBP updates (current: v{CURRENT_VERSION})..."),
            );
        }
        thread::spawn(move || match check_latest_release() {
            Ok(Some(info)) => {
                let _ = tx.send(UpdateMsg::UpdateAvailable(info));
            }
            Ok(None) => {
                let _ = tx.send(UpdateMsg::UpToDate(CURRENT_VERSION.to_string()));
            }
            Err(e) => {
                let _ = tx.send(UpdateMsg::CheckFailed(e));
            }
        });
    }

    fn start_update_download(&mut self, url: String) {
        if self.update_downloading {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        self.update_downloading = true;
        self.update_status = Some(texts(self.lang).update_downloading.to_string());
        thread::spawn(move || {
            let res = download_update(&url);
            let _ = tx.send(UpdateMsg::DownloadFinished(res));
        });
    }

    fn poll_updater(&mut self, ctx: &egui::Context) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.update_rx {
            while let Ok(msg) = rx.try_recv() {
                msgs.push(msg);
            }
        } else {
            return;
        }
        let mut clear = false;
        for msg in msgs {
            match msg {
                UpdateMsg::UpToDate(ver) => {
                    self.update_checking = false;
                    self.update_status = Some(format!("{} (v{ver})", texts(self.lang).update_up_to_date));
                    self.push_log(LogLevel::Ok, format!("UnityBP is up to date (v{ver})."));
                    clear = true;
                }
                UpdateMsg::UpdateAvailable(info) => {
                    self.update_checking = false;
                    self.push_log(
                        LogLevel::Info,
                        format!("New version available on GitHub: {} (current: v{CURRENT_VERSION})", info.latest_version),
                    );
                    self.available_update = Some(info);
                    clear = true;
                }
                UpdateMsg::CheckFailed(err) => {
                    self.update_checking = false;
                    self.push_log(LogLevel::Warn, format!("Update check skipped: {err}"));
                    clear = true;
                }
                UpdateMsg::DownloadFinished(res) => {
                    self.update_downloading = false;
                    clear = true;
                    match res {
                        Ok(new_exe) => {
                            self.push_log(LogLevel::Ok, "Update downloaded — applying and restarting UnityBP...".to_string());
                            match apply_update_and_restart(&new_exe) {
                                Ok(()) => {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                Err(e) => {
                                    self.update_status = Some(format!("Update failed: {e}"));
                                    self.push_log(LogLevel::Error, format!("Failed to apply update: {e}"));
                                }
                            }
                        }
                        Err(e) => {
                            self.update_status = Some(format!("Download failed: {e}"));
                            self.push_log(LogLevel::Error, format!("Update download failed: {e}"));
                        }
                    }
                }
            }
        }
        if clear {
            self.update_rx = None;
        }
    }

    fn set_input_folder(&mut self, path: PathBuf) {
        let s = path.display().to_string();
        self.input_path = s;
        if self.output_path.trim().is_empty() || self.output_path.ends_with("_Recovered") {
            let parent = path.parent().unwrap_or(&path);
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("UnityProject");
            let clean_name = name
                .strip_suffix("_Data")
                .or_else(|| name.strip_suffix("_data"))
                .unwrap_or(name);
            self.output_path = parent
                .join(format!("{clean_name}_Recovered"))
                .display()
                .to_string();
        }
        self.rescan();
    }

    fn rescan(&mut self) {
        let trimmed = self.input_path.trim();
        if trimmed.is_empty() {
            self.build_info = None;
            self.scan_error = None;
            return;
        }
        let path = Path::new(trimmed);
        match scan_build_folder(path) {
            Ok(info) => {
                let msg = format!(
                    "Scanned '{}' — Unity {}, {:?}, {} assets, {} bundles, {} DLLs, {} scenes",
                    info.product_name,
                    info.unity_version,
                    info.backend,
                    info.serialized_files.len(),
                    info.bundle_files.len(),
                    info.managed_dlls.len(),
                    info.scene_files.len()
                );
                self.push_log(LogLevel::Ok, msg);
                self.build_info = Some(info);
                self.scan_error = None;
            }
            Err(e) => {
                self.push_log(LogLevel::Warn, format!("Scan failed: {e}"));
                self.build_info = None;
                self.scan_error = Some(e);
            }
        }
    }

    fn start_recovery(&mut self) {
        let Some(info) = self.build_info.clone() else {
            return;
        };
        let out_str = self.output_path.trim();
        if out_str.is_empty() {
            return;
        }
        let out_dir = PathBuf::from(out_str);
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let options = self.options.clone();
        let lang = self.lang;

        self.is_running = true;
        self.worker_rx = Some(rx);
        self.cancel_flag = cancel.clone();
        self.progress = 0.0;
        self.stats = RecoveryStats::default();
        self.last_output_dir = Some(out_dir.clone());
        self.last_report_file = None;
        let t = texts(self.lang);
        self.status_label = Some((t.running_status.to_string(), COL_INFO));
        self.phase_text = t.phase_init.to_string();
        self.detail_text.clear();

        thread::spawn(move || {
            run_recovery(info, out_dir, options, lang, tx, cancel);
        });
    }

    fn poll_worker(&mut self) {
        let Some(rx) = &self.worker_rx else {
            return;
        };
        let mut finished = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                WorkerMsg::Log(entry) => {
                    self.logs.push(entry);
                    if self.logs.len() > 5000 {
                        self.logs.drain(0..500);
                    }
                }
                WorkerMsg::Progress {
                    fraction,
                    phase,
                    detail,
                } => {
                    self.progress = fraction;
                    self.phase_text = phase;
                    self.detail_text = detail;
                }
                WorkerMsg::Stats(s) => {
                    self.stats = s;
                }
                WorkerMsg::Finished {
                    success,
                    cancelled,
                    output_dir,
                    log_file,
                    report_file,
                    stats,
                } => {
                    self.stats = stats;
                    self.last_output_dir = Some(output_dir);
                    self.last_log_file = log_file;
                    self.last_report_file = report_file;
                    let t = texts(self.lang);
                    self.status_label = if cancelled {
                        Some((t.cancelled_status.to_string(), COL_WARN))
                    } else if success {
                        Some((t.done_status.to_string(), COL_OK))
                    } else {
                        Some((t.failed_status.to_string(), COL_ERR))
                    };
                    self.progress = if cancelled { self.progress } else { 1.0 };
                    self.is_running = false;
                    finished = true;
                }
            }
        }
        if finished {
            self.worker_rx = None;
        }
    }

    fn push_log(&mut self, level: LogLevel, message: String) {
        let timestamp = chrono::Local::now().format("%H:%M:%S").to_string();
        self.logs.push(LogEntry {
            timestamp,
            level,
            message,
        });
    }

    fn logs_as_text(&self) -> String {
        self.logs
            .iter()
            .map(|e| format!("[{}] [{:4}] {}", e.timestamp, e.level.label(), e.message))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl eframe::App for UnityRecoverApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        self.poll_updater(ctx);
        if self.is_running || self.update_checking || self.update_downloading {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        // Handle drag-and-drop folders
        if !self.is_running {
            let dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            });
            if let Some(first) = dropped.into_iter().next() {
                if first.is_dir() {
                    self.set_input_folder(first);
                } else if let Some(parent) = first.parent() {
                    self.set_input_folder(parent.to_path_buf());
                }
            }
        }

        let t = texts(self.lang);

        // Top Header Bar
        egui::TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .fill(BG_APP)
                    .inner_margin(Margin::symmetric(20, 14)),
            )
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // 2-bit Nord cube icon
                    if let Some(tex) = &self.icon_texture {
                        ui.image((tex.id(), Vec2::splat(34.0)));
                    }
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("UnityBP")
                                    .size(18.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            pill_badge(ui, &format!("v{CURRENT_VERSION}"), ACCENT);
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(t.created_by)
                                    .size(11.0)
                                    .color(TEXT_DIM),
                            );
                        });
                        ui.label(RichText::new(t.app_subtitle).size(11.5).color(TEXT_MUTED));
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Guide / Documentation button
                        let guide_btn = egui::Button::new(
                            RichText::new(t.guide_btn).size(12.0).color(TEXT_PRIMARY),
                        )
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(72.0, 28.0));
                        if ui.add(guide_btn).clicked() {
                            self.show_docs = !self.show_docs;
                        }

                        ui.add_space(6.0);

                        // Manual Update Check button
                        let upd_btn = egui::Button::new(
                            RichText::new(t.check_update_btn).size(12.0).color(TEXT_PRIMARY),
                        )
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(78.0, 28.0));
                        if ui
                            .add_enabled(!self.update_checking && !self.update_downloading, upd_btn)
                            .clicked()
                        {
                            self.start_update_check(true);
                        }

                        ui.add_space(8.0);

                        // EN | HU segmented switcher
                        Frame::new()
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::same(2))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (lang, label) in [(Language::En, "EN"), (Language::Hu, "HU")] {
                                    let active = self.lang == lang;
                                    let btn = egui::Button::new(
                                        RichText::new(label).size(11.5).strong().color(if active {
                                            Color32::WHITE
                                        } else {
                                            TEXT_MUTED
                                        }),
                                    )
                                    .fill(if active { ACCENT_BTN } else { Color32::TRANSPARENT })
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(5))
                                    .min_size(Vec2::new(34.0, 22.0));
                                    if ui.add(btn).clicked() {
                                        self.lang = lang;
                                        self.persist_settings();
                                    }
                                }
                            });
                    });
                });
            });

        // Main Body
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG_APP)
                    .inner_margin(Margin::symmetric(20, 4)),
            )
            .show(ctx, |ui| {
                let content_w = ui.available_width().max(200.0);
                ui.set_max_width(content_w);
                ui.spacing_mut().item_spacing.y = 10.0;

                // 1. Folder Selection Card
                card_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    // Input path row
                    ui.label(
                        RichText::new(t.input_label)
                            .size(12.0)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        let resp = ui.add_enabled(
                            !self.is_running,
                            egui::TextEdit::singleline(&mut self.input_path)
                                .hint_text(t.input_hint)
                                .desired_width(ui.available_width() - 188.0)
                                .margin(Margin::symmetric(10, 7)),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.rescan();
                        }
                        if ui
                            .add_enabled(
                                !self.is_running,
                                secondary_button(t.browse_btn, 92.0),
                            )
                            .clicked()
                        {
                            if let Some(folder) = rfd::FileDialog::new()
                                .set_title(t.pick_input_title)
                                .pick_folder()
                            {
                                self.set_input_folder(folder);
                            }
                        }
                        if ui
                            .add_enabled(
                                !self.is_running && !self.input_path.trim().is_empty(),
                                secondary_button(t.rescan_btn, 84.0),
                            )
                            .clicked()
                        {
                            self.rescan();
                        }
                    });

                    // Output path row
                    ui.label(
                        RichText::new(t.output_label)
                            .size(12.0)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            !self.is_running,
                            egui::TextEdit::singleline(&mut self.output_path)
                                .hint_text(t.output_hint)
                                .desired_width(ui.available_width() - 102.0)
                                .margin(Margin::symmetric(10, 7)),
                        );
                        if ui
                            .add_enabled(
                                !self.is_running,
                                secondary_button(t.browse_btn, 92.0),
                            )
                            .clicked()
                        {
                            if let Some(folder) = rfd::FileDialog::new()
                                .set_title(t.pick_output_title)
                                .pick_folder()
                            {
                                self.output_path = folder.display().to_string();
                            }
                        }
                    });

                    ui.label(RichText::new(t.drop_hint).size(11.0).color(TEXT_DIM));
                });

                // 2. Detected Build Summary Card
                card_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(t.build_summary_title)
                                .size(12.5)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        if let Some(info) = &self.build_info {
                            ui.add_space(6.0);
                            let badge_color = match info.backend {
                                ScriptingBackend::Mono => COL_OK,
                                ScriptingBackend::Il2Cpp => COL_WARN,
                                ScriptingBackend::Unknown => TEXT_MUTED,
                            };
                            pill_badge(ui, backend_label(self.lang, info.backend), badge_color);
                            ui.add_space(4.0);
                            let rp_color = match info.render_pipeline {
                                RenderPipeline::Urp => COL_INFO,
                                RenderPipeline::Hdrp => COL_PURPLE,
                                RenderPipeline::BuiltIn => COL_OK,
                                RenderPipeline::Unknown => TEXT_MUTED,
                            };
                            pill_badge(ui, info.render_pipeline.short_label(), rp_color);
                        }
                    });
                    ui.add_space(4.0);

                    if let Some(info) = &self.build_info {
                        egui::Grid::new("build_info_grid")
                            .num_columns(4)
                            .spacing([18.0, 4.0])
                            .show(ui, |ui| {
                                info_kv(ui, t.project_label, &info.product_name);
                                info_kv(ui, t.unity_version_label, &info.unity_version);
                                ui.end_row();
                                info_kv(ui, t.backend_label, backend_label(self.lang, info.backend));
                                info_kv(ui, t.pipeline_label, info.render_pipeline.short_label());
                                ui.end_row();
                                info_kv(ui, t.platform_label, &info.target_platform);
                                info_kv(ui, t.scenes_label, &info.scene_files.len().to_string());
                                ui.end_row();
                                info_kv(ui, t.size_label, &format_bytes(info.total_size_bytes));
                                info_kv(
                                    ui,
                                    t.files_label,
                                    &format!(
                                        "{} / {} / {}",
                                        info.serialized_files.len(),
                                        info.bundle_files.len(),
                                        info.managed_dlls.len()
                                    ),
                                );
                                ui.end_row();
                            });

                        for w in &info.warnings {
                            ui.label(RichText::new(format!("⚠ {w}")).size(11.0).color(COL_WARN));
                        }

                        if info.backend == ScriptingBackend::Mono {
                            ui.add_space(4.0);
                            if info.ilspycmd_path.is_some() {
                                ui.label(
                                    RichText::new(format!("● {}", t.ilspy_detected))
                                        .size(11.0)
                                        .color(COL_OK),
                                );
                            } else {
                                ui.label(
                                    RichText::new(format!("● {}", t.ilspy_missing))
                                        .size(11.0)
                                        .color(COL_WARN),
                                );
                            }
                        } else if info.backend == ScriptingBackend::Il2Cpp {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!("● {}", t.il2cpp_note))
                                    .size(11.0)
                                    .color(COL_WARN),
                            );
                        }
                    } else if let Some(err) = &self.scan_error {
                        ui.label(RichText::new(err).size(12.0).color(COL_WARN));
                    } else {
                        ui.label(RichText::new(t.no_build_detected).size(12.0).color(TEXT_DIM));
                    }
                });

                // 3. Compact Options Card
                card_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new(t.options_title)
                            .size(12.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(3.0);
                    ui.add_enabled_ui(!self.is_running, |ui| {
                        egui::Grid::new("opts_grid")
                            .num_columns(4)
                            .spacing([18.0, 4.0])
                            .show(ui, |ui| {
                                ui.checkbox(&mut self.options.extract_textures, t.opt_textures);
                                ui.checkbox(&mut self.options.extract_meshes, t.opt_meshes);
                                ui.checkbox(&mut self.options.export_fbx, t.opt_fbx);
                                ui.checkbox(&mut self.options.extract_audio, t.opt_audio);
                                ui.end_row();
                                ui.checkbox(
                                    &mut self.options.extract_text_and_shaders,
                                    t.opt_text,
                                );
                                ui.checkbox(&mut self.options.extract_prefabs, t.opt_prefabs);
                                ui.checkbox(&mut self.options.extract_animations, t.opt_animations);
                                ui.checkbox(&mut self.options.extract_terrains, t.opt_terrains);
                                ui.end_row();
                                ui.checkbox(&mut self.options.recover_scripts, t.opt_scripts);
                                ui.checkbox(
                                    &mut self.options.use_ilspycmd_if_available,
                                    t.opt_ilspy,
                                );
                                ui.checkbox(
                                    &mut self.options.export_metadata_json,
                                    t.opt_metadata,
                                );
                                ui.checkbox(
                                    &mut self.options.copy_streaming_assets,
                                    t.opt_streaming,
                                );
                                ui.end_row();
                                ui.checkbox(
                                    &mut self.options.generate_unity_project,
                                    t.opt_project,
                                );
                                ui.checkbox(&mut self.options.copy_raw_managed_dlls, t.opt_raw_dlls);
                                if ui
                                    .checkbox(
                                        &mut self.settings.auto_check_updates,
                                        t.auto_update_opt,
                                    )
                                    .changed()
                                {
                                    self.persist_settings();
                                }
                                ui.end_row();
                            });
                    });
                });

                // 4. Action & Progress Bar Row
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    let can_start = self.build_info.is_some()
                        && !self.output_path.trim().is_empty()
                        && !self.is_running;
                    if !self.is_running {
                        let start_btn = egui::Button::new(
                            RichText::new(t.start_btn)
                                .size(13.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if can_start { ACCENT_BTN } else { BORDER })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(168.0, 34.0));
                        if ui.add_enabled(can_start, start_btn).clicked() {
                            self.start_recovery();
                        }
                    } else {
                        let cancel_btn = egui::Button::new(
                            RichText::new(t.cancel_btn)
                                .size(13.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(COL_ERR)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(120.0, 34.0));
                        if ui.add(cancel_btn).clicked() {
                            self.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    }

                    if let Some(dir) = &self.last_output_dir {
                        if dir.exists() && ui.add(secondary_button(t.open_output_btn, 122.0)).clicked() {
                            open_in_shell(dir);
                        }
                    }
                    if let Some(rep) = &self.last_report_file {
                        if rep.exists() && ui.add(secondary_button(t.open_report_btn, 122.0)).clicked() {
                            open_in_shell(rep);
                        }
                    }
                    if let Some(logf) = &self.last_log_file {
                        if logf.exists()
                            && ui
                                .add(secondary_button(t.open_log_btn, 108.0))
                                .on_hover_text(logf.display().to_string())
                                .clicked()
                        {
                            open_in_shell(logf);
                        }
                    }

                    let (label, color) = self
                        .status_label
                        .clone()
                        .or_else(|| self.update_status.clone().map(|s| (s, ACCENT)))
                        .unwrap_or_else(|| (t.ready_status.to_string(), TEXT_MUTED));
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(RichText::new(label).size(12.0).strong().color(color))
                            .wrap(),
                    );
                });

                // Smooth progress bar
                if self.is_running || self.progress > 0.0 {
                    let bar = egui::ProgressBar::new(self.progress)
                        .desired_height(8.0)
                        .corner_radius(CornerRadius::same(4))
                        .fill(ACCENT);
                    ui.add(bar);
                    if !self.phase_text.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{:.0}%", self.progress * 100.0))
                                    .size(11.0)
                                    .strong()
                                    .color(ACCENT),
                            );
                            ui.label(
                                RichText::new(&self.phase_text)
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                            if !self.detail_text.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("· {}", self.detail_text))
                                            .size(11.0)
                                            .color(TEXT_DIM),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                    }
                }

                // 5. Stat Pills Row
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    stat_pill(ui, t.stat_textures, self.stats.textures_exported, COL_INFO);
                    stat_pill(ui, t.stat_meshes, self.stats.meshes_exported, ACCENT_HOVER);
                    stat_pill(ui, t.stat_fbx, self.stats.fbx_exported, ACCENT_HOVER);
                    stat_pill(ui, t.stat_audio, self.stats.audio_exported, COL_OK);
                    stat_pill(ui, t.stat_shaders, self.stats.shaders_exported, COL_INFO);
                    stat_pill(ui, t.stat_materials, self.stats.materials_exported, TEXT_PRIMARY);
                    stat_pill(ui, t.stat_prefabs, self.stats.prefabs_exported, COL_OK);
                    stat_pill(ui, t.stat_animations, self.stats.animations_exported, COL_PURPLE);
                    if self.stats.terrains_exported > 0 {
                        stat_pill(ui, t.stat_terrains, self.stats.terrains_exported, COL_OK);
                    }
                    stat_pill(ui, t.stat_text, self.stats.text_exported, TEXT_PRIMARY);
                    stat_pill(ui, t.stat_scripts, self.stats.scripts_exported, COL_OK);
                    stat_pill(ui, t.stat_metadata, self.stats.metadata_exported, TEXT_MUTED);
                    stat_pill(ui, t.stat_skipped, self.stats.skipped_items, COL_WARN);
                });

                // 6. Detailed Log Console Card (fills remaining height)
                let avail = ui.available_height().max(120.0);
                let log_card_w = (content_w - 24.0).max(180.0);
                Frame::new()
                    .fill(BG_CARD_ALT)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_max_width(log_card_w);
                        ui.set_min_width(log_card_w);
                        ui.set_min_height((avail - 24.0).max(100.0));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                            ui.label(
                                RichText::new(t.log_title)
                                    .size(12.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(4.0);
                            for (flt, label) in [
                                (None, t.log_all),
                                (Some(LogLevel::Info), "INFO"),
                                (Some(LogLevel::Ok), "OK"),
                                (Some(LogLevel::Warn), "WARN"),
                                (Some(LogLevel::Skip), "SKIP"),
                                (Some(LogLevel::Error), "ERR"),
                            ] {
                                let active = self.log_filter == flt;
                                let btn = egui::Button::new(
                                    RichText::new(label).size(10.5).color(if active {
                                        Color32::WHITE
                                    } else {
                                        TEXT_MUTED
                                    }),
                                )
                                .fill(if active { ACCENT_BTN } else { Color32::TRANSPARENT })
                                .stroke(Stroke::new(1.0_f32, if active { ACCENT } else { BORDER }))
                                .corner_radius(CornerRadius::same(5))
                                .min_size(Vec2::new(36.0, 20.0));
                                if ui.add(btn).clicked() {
                                    self.log_filter = flt;
                                }
                            }

                            ui.separator();
                            if ui.small_button(t.log_clear).clicked() {
                                self.logs.clear();
                            }
                            let copied = self
                                .copied_until
                                .map(|u| Instant::now() < u)
                                .unwrap_or(false);
                            let copy_lbl = if copied { t.log_copied } else { t.log_copy };
                            if ui.small_button(copy_lbl).clicked() {
                                ctx.copy_text(self.logs_as_text());
                                self.copied_until =
                                    Some(Instant::now() + std::time::Duration::from_secs(2));
                            }
                            if ui.small_button(t.log_save).clicked() {
                                if let Some(save_path) = rfd::FileDialog::new()
                                    .set_title(t.save_log_title)
                                    .set_file_name("unitybp.log")
                                    .save_file()
                                {
                                    let _ = fs::write(save_path, self.logs_as_text());
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        ScrollArea::vertical()
                            .id_salt("log_scroll")
                            .auto_shrink([false, false])
                            .stick_to_bottom(self.auto_scroll_log)
                            .show(ui, |ui| {
                                if self.logs.is_empty() {
                                    ui.label(
                                        RichText::new(t.log_empty)
                                            .size(11.5)
                                            .color(TEXT_DIM)
                                            .monospace(),
                                    );
                                } else {
                                    for entry in &self.logs {
                                        if let Some(flt) = self.log_filter {
                                            if entry.level != flt {
                                                continue;
                                            }
                                        }
                                        let color = match entry.level {
                                            LogLevel::Info => COL_INFO,
                                            LogLevel::Ok => COL_OK,
                                            LogLevel::Warn => COL_WARN,
                                            LogLevel::Skip => COL_SKIP,
                                            LogLevel::Error => COL_ERR,
                                        };
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            ui.label(
                                                RichText::new(&entry.timestamp)
                                                    .size(11.0)
                                                    .color(TEXT_DIM)
                                                    .monospace(),
                                            );
                                            ui.label(
                                                RichText::new(format!("[{:4}]", entry.level.label()))
                                                    .size(11.0)
                                                    .color(color)
                                                    .strong()
                                                    .monospace(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&entry.message)
                                                        .size(11.0)
                                                        .color(TEXT_PRIMARY)
                                                        .monospace(),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    }
                                }
                            });
                    });
            });

        // Startup Splash Popup (auto-dismisses after 2.4s or immediately on click/key)
        if self.show_splash {
            let elapsed = self.splash_started.elapsed().as_secs_f32();
            let duration = 2.4_f32;
            let frac = (elapsed / duration).clamp(0.0, 1.0);
            if elapsed >= duration
                || ctx.input(|i| {
                    i.pointer.any_pressed()
                        || i.key_pressed(egui::Key::Enter)
                        || i.key_pressed(egui::Key::Escape)
                        || i.key_pressed(egui::Key::Space)
                })
            {
                self.show_splash = false;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            }

            // Subtle dark overlay behind the popup
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("splash_backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    ui.painter().rect_filled(
                        screen,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(46, 52, 64, 215),
                    );
                    let _ = ui.allocate_rect(screen, egui::Sense::click());
                });

            egui::Window::new("UnityBP Splash")
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .order(egui::Order::Tooltip)
                .fixed_size(Vec2::new(360.0, 224.0))
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .frame(
                    Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.5_f32, ACCENT))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(28, 24)),
                )
                .show(ctx, |ui| {
                    ui.vertical_centered(|ui| {
                        if let Some(tex) = &self.icon_texture {
                            ui.image((tex.id(), Vec2::splat(64.0)));
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("UnityBP")
                                    .size(24.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            pill_badge(ui, &format!("v{CURRENT_VERSION}"), ACCENT);
                        });
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(t.app_subtitle)
                                .size(11.5)
                                .color(ACCENT),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(t.created_by)
                                .size(12.5)
                                .strong()
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(14.0);
                        let bar = egui::ProgressBar::new(frac)
                            .desired_height(6.0)
                            .desired_width(240.0)
                            .corner_radius(CornerRadius::same(3))
                            .fill(ACCENT);
                        ui.add(bar);
                        ui.add_space(6.0);
                        ui.label(RichText::new(t.splash_hint).size(10.5).color(TEXT_DIM));
                    });
                });
        }

        // Update Available Modal
        if !self.show_splash {
            if let Some(upd) = self.available_update.clone() {
                let mut dismiss = false;
                let mut do_update = false;
                egui::Window::new(t.update_title)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(440.0)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .frame(
                        Frame::new()
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.5_f32, ACCENT))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(18)),
                    )
                    .show(ctx, |ui| {
                        ui.label(
                            RichText::new(t.update_available_msg)
                                .size(12.5)
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            pill_badge(ui, &format!("v{CURRENT_VERSION}"), TEXT_MUTED);
                            ui.label(RichText::new("→").color(ACCENT).strong());
                            pill_badge(ui, &upd.latest_version, COL_OK);
                        });
                        if !upd.notes.trim().is_empty() {
                            ui.add_space(8.0);
                            ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                                ui.label(
                                    RichText::new(upd.notes.trim())
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                        }
                        if self.update_downloading {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(t.update_downloading)
                                    .size(12.0)
                                    .color(ACCENT),
                            );
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let upd_now = egui::Button::new(
                                RichText::new(t.update_now_btn)
                                    .size(12.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            )
                            .fill(ACCENT_BTN)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(7))
                            .min_size(Vec2::new(160.0, 32.0));
                            if ui.add_enabled(!self.update_downloading, upd_now).clicked() {
                                do_update = true;
                            }
                            if ui
                                .add_enabled(
                                    !self.update_downloading,
                                    secondary_button(t.update_later_btn, 92.0),
                                )
                                .clicked()
                            {
                                dismiss = true;
                            }
                        });
                    });
                if do_update {
                    self.start_update_download(upd.download_url);
                } else if dismiss {
                    self.available_update = None;
                }
            }
        }

        // Built-in Detailed Documentation Modal
        if self.show_docs {
            egui::Window::new(t.doc_title)
                .collapsible(false)
                .resizable(true)
                .default_width(680.0)
                .default_height(500.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .frame(
                    Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(t.created_by)
                            .size(11.5)
                            .strong()
                            .color(ACCENT),
                    );
                    ui.add_space(6.0);
                    ScrollArea::vertical()
                        .max_height(410.0)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 10.0;
                            for (heading, body) in t.doc_sections {
                                ui.label(
                                    RichText::new(*heading)
                                        .size(13.5)
                                        .strong()
                                        .color(ACCENT_HOVER),
                                );
                                ui.label(RichText::new(*body).size(12.0).color(TEXT_PRIMARY));
                                ui.add_space(4.0);
                            }
                        });
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(secondary_button(t.close_btn, 92.0)).clicked() {
                            self.show_docs = false;
                        }
                    });
                });
        }
    }
}

fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 11))
}

fn secondary_button(text: &str, width: f32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(12.0).color(TEXT_PRIMARY))
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(7))
        .min_size(Vec2::new(width, 30.0))
}

fn pill_badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 32))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90)))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).strong().color(color));
        });
}

fn stat_pill(ui: &mut egui::Ui, label: &str, count: usize, color: Color32) {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(
                    RichText::new(count.to_string())
                        .size(12.5)
                        .strong()
                        .color(if count > 0 { color } else { TEXT_DIM }),
                );
                ui.label(RichText::new(label).size(11.0).color(TEXT_MUTED));
            });
        });
}

fn info_kv(ui: &mut egui::Ui, key: &str, val: &str) {
    ui.label(RichText::new(format!("{key}:")).size(11.5).color(TEXT_DIM));
    ui.label(RichText::new(val).size(11.5).strong().color(TEXT_PRIMARY));
}

fn open_in_shell(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer.exe").arg(path).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = Command::new("xdg-open").arg(path).spawn();
    }
}

fn load_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, &img.into_raw());
    Some(ctx.load_texture("unitybp_icon", color_image, egui::TextureOptions::NEAREST))
}

fn apply_minimal_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_CARD;
    visuals.panel_fill = BG_APP;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_fill = BG_INPUT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(76, 86, 106); // Nord3
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.bg_fill = ACCENT_BTN;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(136, 192, 208, 95);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    ctx.set_visuals(visuals);
}
