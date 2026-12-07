//! osu!lazer-inspired minimal single-screen GUI for lazer2stable.

use crate::icons::*;
use crossbeam_channel::{Receiver, Sender};
use egui::{vec2, Align, Align2, Color32, CornerRadius, Id, Layout, RichText, Sense, Stroke, Ui};
use lazer2stable_core::beatmaps::{copy_to_songs, InstalledBeatmaps};
use lazer2stable_core::bridge::{fetch_beatmaps, fetch_skins};
use lazer2stable_core::config::Config;
use lazer2stable_core::detector;
use lazer2stable_core::models::{BeatmapSetDump, SkinDump};
use lazer2stable_core::skins::{export_skin_as, unique_sanitized_name};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const APP_LOGO: egui::ImageSource<'static> = egui::include_image!("../../../docs/logo-64.png");

const BG_DARK: Color32 = Color32::from_rgb(24, 24, 31);
const HEADER_BG: Color32 = Color32::from_rgb(19, 19, 25);
const POPUP_BG: Color32 = Color32::from_rgb(28, 28, 38);
const POPUP_BORDER: Color32 = Color32::from_rgb(62, 62, 84);

const CARD_OFF_BG: Color32 = Color32::from_rgb(32, 32, 43);
const CARD_OFF_HOVER: Color32 = Color32::from_rgb(39, 39, 53);
const CARD_OFF_BORDER: Color32 = Color32::from_rgb(52, 52, 70);

const PINK: Color32 = Color32::from_rgb(255, 102, 170);
const PINK_CARD_BG: Color32 = Color32::from_rgb(44, 29, 40);
const PINK_CARD_HOVER: Color32 = Color32::from_rgb(54, 35, 49);

const VIOLET: Color32 = Color32::from_rgb(155, 123, 255);
const VIOLET_CARD_BG: Color32 = Color32::from_rgb(36, 31, 53);
const VIOLET_CARD_HOVER: Color32 = Color32::from_rgb(45, 39, 66);

const DANGER: Color32 = Color32::from_rgb(220, 72, 96);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(238, 238, 246);
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 148, 173);
const TEXT_ERROR: Color32 = Color32::from_rgb(255, 118, 134);

const SWITCH_OFF_TRACK: Color32 = Color32::from_rgb(56, 56, 74);
const SWITCH_OFF_KNOB: Color32 = Color32::from_rgb(145, 145, 168);

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Log(String),
    Progress {
        current: usize,
        total: usize,
        item_name: String,
    },
    Done {
        succeeded: usize,
        failed: usize,
        cancelled: bool,
    },
    Error(String),
    SkinsLoaded(Vec<SkinDump>),
    BeatmapsLoaded {
        beatmaps: Vec<BeatmapSetDump>,
        already_installed: usize,
    },
    ScanComplete {
        skins_ok: bool,
        beatmaps_ok: bool,
    },
}

/// Editable text buffers for the two game folder inputs in Settings.
struct FolderInputs {
    lazer_dir: String,
    stable_dir: String,
    dirty: bool,
}

impl FolderInputs {
    fn from_config(config: &Config) -> Self {
        let to_str = |opt: &Option<PathBuf>| {
            opt.as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Self {
            lazer_dir: to_str(&config.paths.lazer_dir),
            stable_dir: to_str(&config.paths.stable_dir),
            dirty: false,
        }
    }
}

pub struct Lazer2StableApp {
    config: Config,
    config_path: PathBuf,
    folders: FolderInputs,

    // Settings overlay state
    show_settings: bool,
    show_logs: bool,

    // Loaded library items
    skins: Vec<SkinDump>,
    beatmaps: Vec<BeatmapSetDump>,
    already_installed_maps: usize,
    is_scanning: bool,

    // Migration execution state
    is_migrating: bool,
    cancel_flag: Arc<AtomicBool>,
    progress_current: usize,
    progress_total: usize,
    status_text: String,
    status_is_error: bool,
    logs: Vec<String>,

    // Channels
    event_tx: Sender<WorkerEvent>,
    event_rx: Receiver<WorkerEvent>,
}

impl Lazer2StableApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG_DARK;
        visuals.window_fill = POPUP_BG;
        visuals.window_stroke = Stroke::new(1.0_f32, POPUP_BORDER);
        visuals.window_corner_radius = CornerRadius::same(12);
        visuals.override_text_color = Some(TEXT_PRIMARY);
        visuals.selection.bg_fill = PINK.gamma_multiply(0.35);
        visuals.selection.stroke = Stroke::new(1.0_f32, PINK);
        cc.egui_ctx.set_visuals(visuals);

        let config_path = PathBuf::from("config.toml");
        let config = Config::load_or_default(&config_path).unwrap_or_default();
        let folders = FolderInputs::from_config(&config);

        let (event_tx, event_rx) = crossbeam_channel::unbounded();

        let mut app = Self {
            config,
            config_path,
            folders,
            show_settings: false,
            show_logs: false,
            skins: Vec::new(),
            beatmaps: Vec::new(),
            already_installed_maps: 0,
            is_scanning: false,
            is_migrating: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            progress_current: 0,
            progress_total: 0,
            status_text: "Ready".to_string(),
            status_is_error: false,
            logs: Vec::new(),
            event_tx,
            event_rx,
        };

        app.trigger_scan();
        app
    }

    /// Triggers background scan of skins, beatmaps, and existing stable Songs/.
    pub fn trigger_scan(&mut self) {
        if self.is_scanning || self.is_migrating {
            return;
        }

        self.is_scanning = true;
        self.status_is_error = false;
        self.status_text = "Scanning osu!lazer library...".to_string();

        let tx = self.event_tx.clone();
        let config = self.config.clone();

        thread::spawn(move || {
            let (lazer_dir, realm_path) = config.paths.resolve_lazer_paths();
            let (_, songs_dir, _) = config.paths.resolve_stable_paths();

            let Some(lazer_dir) = lazer_dir else {
                let _ = tx.send(WorkerEvent::Error(
                    "osu!lazer folder not found — set it in Settings".to_string(),
                ));
                return;
            };

            let realm_path = realm_path.unwrap_or_else(|| detector::default_realm_path(&lazer_dir));

            if !realm_path.is_file() {
                let _ = tx.send(WorkerEvent::Error(format!(
                    "client.realm not found in {}",
                    lazer_dir.display()
                )));
                return;
            }

            let bridge_bin = config.paths.bridge_binary.as_deref();

            let skins_ok = match fetch_skins(&realm_path, bridge_bin) {
                Ok(skins) => {
                    let _ = tx.send(WorkerEvent::Log(format!(
                        "Found {} custom skin(s) in lazer",
                        skins.len()
                    )));
                    let _ = tx.send(WorkerEvent::SkinsLoaded(skins));
                    true
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Log(format!("Failed to scan skins: {e:#}")));
                    false
                }
            };

            let beatmaps_ok = match fetch_beatmaps(&realm_path, bridge_bin) {
                Ok(beatmaps) => {
                    let already_installed = songs_dir
                        .as_deref()
                        .map(|s_dir| {
                            let existing = InstalledBeatmaps::scan(s_dir);
                            beatmaps.iter().filter(|b| existing.contains(b)).count()
                        })
                        .unwrap_or(0);

                    let _ = tx.send(WorkerEvent::Log(format!(
                        "Found {} beatmap set(s) in lazer ({} already in stable)",
                        beatmaps.len(),
                        already_installed
                    )));
                    let _ = tx.send(WorkerEvent::BeatmapsLoaded {
                        beatmaps,
                        already_installed,
                    });
                    true
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Log(format!("Failed to scan beatmaps: {e:#}")));
                    false
                }
            };

            let _ = tx.send(WorkerEvent::ScanComplete {
                skins_ok,
                beatmaps_ok,
            });
        });
    }

    /// Starts the local offline migration in a background thread.
    pub fn start_migration(&mut self) {
        if self.is_migrating || self.is_scanning {
            return;
        }

        self.is_migrating = true;
        self.status_is_error = false;
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.progress_current = 0;
        self.progress_total = 0;
        self.status_text = "Starting migration...".to_string();

        let tx = self.event_tx.clone();
        let cancel = self.cancel_flag.clone();
        let config = self.config.clone();
        let skins_to_export = self.skins.clone();
        let beatmaps_to_export = self.beatmaps.clone();

        thread::spawn(move || {
            let (lazer_dir, _) = config.paths.resolve_lazer_paths();
            let (_, songs_dir, skins_dir) = config.paths.resolve_stable_paths();

            let Some(lazer_dir) = lazer_dir else {
                let _ = tx.send(WorkerEvent::Error(
                    "osu!lazer folder not found — set it in Settings".to_string(),
                ));
                return;
            };

            if config.beatmaps.enabled && songs_dir.is_none() {
                let _ = tx.send(WorkerEvent::Error(
                    "osu!stable folder not found — set it in Settings".to_string(),
                ));
                return;
            }

            if config.skins.enabled && !config.skins.export_as_osk && skins_dir.is_none() {
                let _ = tx.send(WorkerEvent::Error(
                    "osu!stable folder not found — set it in Settings".to_string(),
                ));
                return;
            }

            let files_dir = lazer_dir.join("files");

            // Prepare beatmaps list upfront so the progress bar reflects the whole migration
            let mut beatmaps = if config.beatmaps.enabled {
                beatmaps_to_export
            } else {
                Vec::new()
            };

            if config.beatmaps.enabled && config.beatmaps.skip_existing {
                if let Some(ref s_dir) = songs_dir {
                    let existing = InstalledBeatmaps::scan(s_dir);
                    let before = beatmaps.len();
                    beatmaps.retain(|b| !existing.contains(b));
                    let skipped = before - beatmaps.len();
                    if skipped > 0 {
                        let _ = tx.send(WorkerEvent::Log(format!(
                            "Skipped {skipped} beatmap set(s) already in stable"
                        )));
                    }
                }
            }

            let skins = if config.skins.enabled {
                skins_to_export
            } else {
                Vec::new()
            };

            let grand_total = beatmaps.len() + skins.len();
            if grand_total == 0 {
                let _ = tx.send(WorkerEvent::Done {
                    succeeded: 0,
                    failed: 0,
                    cancelled: false,
                });
                return;
            }

            let _ = tx.send(WorkerEvent::Progress {
                current: 0,
                total: grand_total,
                item_name: "Preparing...".to_string(),
            });

            let total_succeeded = AtomicUsize::new(0);
            let total_failed = AtomicUsize::new(0);
            let completed = AtomicUsize::new(0);

            // 1. Copy Beatmaps directly into Songs/
            if !beatmaps.is_empty() && !cancel.load(Ordering::SeqCst) {
                let Some(ref s_dir) = songs_dir else {
                    let _ = tx.send(WorkerEvent::Error(
                        "osu!stable folder not found — set it in Settings".to_string(),
                    ));
                    return;
                };

                let mut used_names = HashSet::new();
                let work_items: Vec<_> = beatmaps
                    .into_iter()
                    .map(|set| {
                        let folder =
                            unique_sanitized_name(&set.target_folder_name(), &mut used_names);
                        (set, folder)
                    })
                    .collect();

                let no_video = config.beatmaps.no_video;
                let next_idx = AtomicUsize::new(0);
                let worker_count = thread::available_parallelism()
                    .map(|n| n.get().clamp(1, 4))
                    .unwrap_or(2);

                thread::scope(|scope| {
                    for _ in 0..worker_count {
                        scope.spawn(|| loop {
                            if cancel.load(Ordering::SeqCst) {
                                break;
                            }
                            let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                            let Some((set, folder_name)) = work_items.get(idx) else {
                                break;
                            };

                            let label = set.display_label();
                            match copy_to_songs(set, &files_dir, s_dir, folder_name, no_video) {
                                Ok(_) => {
                                    total_succeeded.fetch_add(1, Ordering::SeqCst);
                                }
                                Err(err) => {
                                    total_failed.fetch_add(1, Ordering::SeqCst);
                                    let _ = tx.send(WorkerEvent::Log(format!(
                                        "Beatmap failed '{label}': {err:#}"
                                    )));
                                }
                            }

                            let done = completed.fetch_add(1, Ordering::SeqCst) + 1;
                            let _ = tx.send(WorkerEvent::Progress {
                                current: done,
                                total: grand_total,
                                item_name: label,
                            });
                        });
                    }
                });
            }

            // 2. Copy/Export Custom Skins
            if !skins.is_empty() && !cancel.load(Ordering::SeqCst) {
                if skins_dir.is_none() {
                    let _ = tx.send(WorkerEvent::Log(
                        "Warning: osu!stable folder not set; only .osk exports will be created."
                            .to_string(),
                    ));
                }

                let osk_export_dir = config.paths.cache_dir.join("skins");
                let mut used_skin_names = HashSet::new();

                for skin in skins {
                    if cancel.load(Ordering::SeqCst) {
                        let _ =
                            tx.send(WorkerEvent::Log("Migration cancelled by user.".to_string()));
                        break;
                    }

                    let unique_name = unique_sanitized_name(&skin.name, &mut used_skin_names);
                    let osk_path = if config.skins.export_as_osk {
                        Some(osk_export_dir.join(format!("{unique_name}.osk")))
                    } else {
                        None
                    };

                    match export_skin_as(
                        &skin,
                        &unique_name,
                        &files_dir,
                        osk_path.as_deref(),
                        skins_dir.as_deref(),
                    ) {
                        Ok(()) => {
                            total_succeeded.fetch_add(1, Ordering::SeqCst);
                            let _ =
                                tx.send(WorkerEvent::Log(format!("Copied skin: {}", skin.name)));
                        }
                        Err(e) => {
                            total_failed.fetch_add(1, Ordering::SeqCst);
                            let _ = tx.send(WorkerEvent::Log(format!(
                                "Skin failed '{}': {e:#}",
                                skin.name
                            )));
                        }
                    }

                    let done = completed.fetch_add(1, Ordering::SeqCst) + 1;
                    let _ = tx.send(WorkerEvent::Progress {
                        current: done,
                        total: grand_total,
                        item_name: format!("Skin: {}", skin.name),
                    });
                }
            }

            let _ = tx.send(WorkerEvent::Done {
                succeeded: total_succeeded.load(Ordering::SeqCst),
                failed: total_failed.load(Ordering::SeqCst),
                cancelled: cancel.load(Ordering::SeqCst),
            });
        });
    }

    /// Cancels ongoing migration.
    pub fn cancel_migration(&mut self) {
        if self.is_migrating {
            self.cancel_flag.store(true, Ordering::SeqCst);
            self.status_text = "Cancelling...".to_string();
        }
    }

    fn save_settings(&mut self) {
        let should_rescan = self.folders.dirty;
        self.folders.dirty = false;

        if let Err(e) = self.config.save(&self.config_path) {
            self.status_is_error = true;
            self.status_text = format!("Failed to save config: {e}");
        } else if should_rescan {
            self.trigger_scan();
        } else {
            self.status_is_error = false;
            self.status_text = "Settings saved".to_string();
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                WorkerEvent::Log(msg) => {
                    self.logs.push(msg);
                }
                WorkerEvent::Progress {
                    current,
                    total,
                    item_name,
                } => {
                    self.progress_current = current;
                    self.progress_total = total;
                    self.status_is_error = false;
                    self.status_text = format!("{current}/{total} — {item_name}");
                }
                WorkerEvent::Done {
                    succeeded,
                    failed,
                    cancelled,
                } => {
                    self.is_migrating = false;
                    let summary = if cancelled {
                        self.status_is_error = false;
                        format!("Cancelled • {succeeded} transferred, {failed} failed")
                    } else if succeeded == 0 && failed == 0 {
                        self.status_is_error = false;
                        "Everything selected is already in osu!stable".to_string()
                    } else if failed > 0 {
                        self.status_is_error = true;
                        format!("Finished with errors • {succeeded} ok, {failed} failed")
                    } else {
                        self.status_is_error = false;
                        format!("Done! Transferred {succeeded} item(s)")
                    };
                    self.status_text = summary.clone();
                    self.logs.push(summary);
                    // Refresh installed beatmap counts after migration
                    if !cancelled && succeeded > 0 {
                        self.refresh_installed_count();
                    }
                }
                WorkerEvent::Error(err) => {
                    self.is_migrating = false;
                    self.is_scanning = false;
                    self.status_is_error = true;
                    self.status_text = err.clone();
                    self.logs.push(format!("ERROR: {err}"));
                }
                WorkerEvent::SkinsLoaded(skins) => {
                    self.skins = skins;
                }
                WorkerEvent::BeatmapsLoaded {
                    beatmaps,
                    already_installed,
                } => {
                    self.beatmaps = beatmaps;
                    self.already_installed_maps = already_installed;
                }
                WorkerEvent::ScanComplete {
                    skins_ok,
                    beatmaps_ok,
                } => {
                    self.is_scanning = false;
                    match (skins_ok, beatmaps_ok) {
                        (true, true) => {
                            self.status_is_error = false;
                            self.status_text = "Ready to migrate".to_string();
                        }
                        (false, false) => {
                            self.status_is_error = true;
                            self.status_text = "Scan failed — check Logs in Settings".to_string();
                        }
                        _ => {
                            self.status_is_error = true;
                            self.status_text =
                                "Scan finished with warnings — check Logs".to_string();
                        }
                    }
                }
            }
        }
    }

    fn refresh_installed_count(&mut self) {
        let (_, songs_dir, _) = self.config.paths.resolve_stable_paths();
        if let Some(s_dir) = songs_dir {
            let existing = InstalledBeatmaps::scan(&s_dir);
            self.already_installed_maps = self
                .beatmaps
                .iter()
                .filter(|b| existing.contains(b))
                .count();
        }
    }

    fn beatmaps_subtitle(&self) -> String {
        if self.is_scanning && self.beatmaps.is_empty() {
            return "Scanning osu!lazer library...".to_string();
        }
        let total = self.beatmaps.len();
        if total == 0 {
            return "No beatmap sets found".to_string();
        }
        if self.config.beatmaps.skip_existing {
            let new_count = total.saturating_sub(self.already_installed_maps);
            if new_count == 0 {
                format!("{total} sets in lazer • all already in stable")
            } else if self.already_installed_maps > 0 {
                format!("{total} sets in lazer • {new_count} new to copy")
            } else {
                format!("{total} sets ready to copy")
            }
        } else {
            format!("{total} sets ready to copy")
        }
    }

    fn skins_subtitle(&self) -> String {
        if self.is_scanning && self.skins.is_empty() {
            return "Scanning osu!lazer library...".to_string();
        }
        let total = self.skins.len();
        if total == 0 {
            "No custom skins found".to_string()
        } else if total == 1 {
            "1 custom skin ready to copy".to_string()
        } else {
            format!("{total} custom skins ready to copy")
        }
    }
}

impl eframe::App for Lazer2StableApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        if self.is_migrating || self.is_scanning {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        // Top header: logo on the left, Rescan + Settings gear in the top-right corner
        egui::TopBottomPanel::top("header_panel")
            .frame(
                egui::Frame::NONE
                    .fill(HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(20, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(APP_LOGO).fit_to_exact_size(vec2(28.0, 28.0)));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("lazer2stable")
                            .size(20.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Settings gear button in the top-right corner
                        let gear_tint = if self.show_settings {
                            PINK
                        } else {
                            TEXT_PRIMARY
                        };
                        let gear_fill = if self.show_settings {
                            PINK.gamma_multiply(0.18)
                        } else {
                            CARD_OFF_BG
                        };
                        let gear_stroke = if self.show_settings {
                            Stroke::new(1.5_f32, PINK)
                        } else {
                            Stroke::new(1.0_f32, CARD_OFF_BORDER)
                        };
                        let gear_btn = ui
                            .add(
                                egui::Button::image(
                                    egui::Image::new(ICON_SETTINGS)
                                        .tint(gear_tint)
                                        .fit_to_exact_size(vec2(18.0, 18.0)),
                                )
                                .fill(gear_fill)
                                .stroke(gear_stroke)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(vec2(34.0, 34.0)),
                            )
                            .on_hover_text("Settings");
                        if gear_btn.clicked() {
                            self.show_settings = !self.show_settings;
                        }

                        ui.add_space(6.0);

                        if self.is_scanning {
                            ui.spinner();
                        } else {
                            let rescan = ui
                                .add_enabled(
                                    !self.is_migrating,
                                    egui::Button::new(
                                        RichText::new("Rescan").size(12.5).color(TEXT_MUTED),
                                    )
                                    .fill(CARD_OFF_BG)
                                    .stroke(Stroke::new(1.0_f32, CARD_OFF_BORDER))
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(vec2(68.0, 34.0)),
                                )
                                .on_hover_text("Rescan osu!lazer library");
                            if rescan.clicked() {
                                self.trigger_scan();
                            }
                        }
                    });
                });
            });

        // Bottom migration action button + slim progress bar + compact status
        egui::TopBottomPanel::bottom("action_panel")
            .frame(
                egui::Frame::NONE
                    .fill(HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(20, 16)),
            )
            .show(ctx, |ui| {
                let content_w = ui.available_width().min(640.0);
                let side_pad = ((ui.available_width() - content_w) * 0.5).max(0.0);
                ui.horizontal(|ui| {
                    if side_pad > 0.0 {
                        ui.add_space(side_pad);
                    }
                    ui.allocate_ui_with_layout(
                        vec2(content_w, ui.available_height()),
                        Layout::top_down(Align::Min),
                        |ui| {
                            let can_start = !self.is_scanning
                                && (self.config.beatmaps.enabled || self.config.skins.enabled);

                            if self.is_migrating {
                                let cancel_btn = ui.add_sized(
                                    vec2(content_w, 48.0),
                                    egui::Button::new(
                                        RichText::new("Cancel Migration")
                                            .size(16.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(DANGER)
                                    .corner_radius(CornerRadius::same(10)),
                                );
                                if cancel_btn.clicked() {
                                    self.cancel_migration();
                                }
                            } else {
                                let fill = if can_start { PINK } else { SWITCH_OFF_TRACK };
                                let text_color = if can_start {
                                    Color32::WHITE
                                } else {
                                    TEXT_MUTED
                                };
                                let start_btn = ui.add_enabled_ui(can_start, |ui| {
                                    ui.add_sized(
                                        vec2(content_w, 48.0),
                                        egui::Button::new(
                                            RichText::new("Start Migration")
                                                .size(16.0)
                                                .strong()
                                                .color(text_color),
                                        )
                                        .fill(fill)
                                        .corner_radius(CornerRadius::same(10)),
                                    )
                                });
                                if start_btn.inner.clicked() {
                                    self.start_migration();
                                }
                            }

                            ui.add_space(10.0);

                            // Slim osu!-styled progress bar
                            let fraction = if self.progress_total > 0 {
                                (self.progress_current as f32 / self.progress_total as f32)
                                    .clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            draw_progress_bar(ui, fraction, self.is_migrating);

                            ui.add_space(6.0);

                            ui.horizontal(|ui| {
                                let color = if self.status_is_error {
                                    TEXT_ERROR
                                } else {
                                    TEXT_MUTED
                                };
                                ui.label(RichText::new(&self.status_text).size(12.5).color(color));

                                if !self.logs.is_empty() {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(format!(
                                                        "Logs ({})",
                                                        self.logs.len()
                                                    ))
                                                    .size(11.5)
                                                    .color(if self.status_is_error {
                                                        TEXT_ERROR
                                                    } else {
                                                        TEXT_MUTED
                                                    }),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            self.show_settings = true;
                                            self.show_logs = true;
                                        }
                                    });
                                }
                            });
                        },
                    );
                });
            });

        // Main center screen: just two bold osu!lazer-style toggle cards
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(20, 18)),
            )
            .show(ctx, |ui| {
                let content_w = ui.available_width().min(640.0);
                let side_pad = ((ui.available_width() - content_w) * 0.5).max(0.0);
                // Gently center vertically when the window is taller than the compact layout
                let block_h = 236.0;
                let top_pad = ((ui.available_height() - block_h) * 0.42).max(0.0);
                if top_pad > 0.0 {
                    ui.add_space(top_pad);
                }

                ui.horizontal(|ui| {
                    if side_pad > 0.0 {
                        ui.add_space(side_pad);
                    }
                    ui.allocate_ui_with_layout(
                        vec2(content_w, block_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.label(
                                RichText::new(
                                    "Choose what to transfer from osu!lazer to osu!stable",
                                )
                                .size(13.5)
                                .color(TEXT_MUTED),
                            );
                            ui.add_space(14.0);

                            let interactive = !self.is_migrating;
                            let beatmaps_sub = self.beatmaps_subtitle();
                            let skins_sub = self.skins_subtitle();

                            migration_toggle_card(
                                ui,
                                Id::new("card_beatmaps"),
                                &mut self.config.beatmaps.enabled,
                                interactive,
                                PINK,
                                PINK_CARD_BG,
                                PINK_CARD_HOVER,
                                ICON_BEATMAPS,
                                "Beatmaps",
                                &beatmaps_sub,
                            );

                            ui.add_space(14.0);

                            migration_toggle_card(
                                ui,
                                Id::new("card_skins"),
                                &mut self.config.skins.enabled,
                                interactive,
                                VIOLET,
                                VIOLET_CARD_BG,
                                VIOLET_CARD_HOVER,
                                ICON_SKINS,
                                "Skins",
                                &skins_sub,
                            );
                        },
                    );
                });
            });

        // Corner Settings popup window
        if self.show_settings {
            self.render_settings_popup(ctx);
        }
    }
}

impl Lazer2StableApp {
    fn render_settings_popup(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let max_w = (ctx.screen_rect().width() - 28.0).clamp(300.0, 400.0);

        egui::Window::new(RichText::new("Settings").strong().size(15.0))
            .open(&mut open)
            .anchor(Align2::RIGHT_TOP, vec2(-14.0, 56.0))
            .min_width(max_w)
            .max_width(max_w)
            .collapsible(false)
            .resizable(false)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(POPUP_BG)
                    .stroke(Stroke::new(1.5_f32, POPUP_BORDER))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.is_migrating, |ui| {
                    ui.label(
                        RichText::new("Game Folders")
                            .size(12.5)
                            .strong()
                            .color(PINK),
                    );
                    ui.add_space(6.0);

                    if render_folder_row(
                        ui,
                        "osu!lazer",
                        &mut self.folders.lazer_dir,
                        &mut self.config.paths.lazer_dir,
                        "Auto-detected osu!lazer folder",
                    ) {
                        self.config.paths.realm_path = None;
                        self.folders.dirty = true;
                    }

                    ui.add_space(8.0);

                    if render_folder_row(
                        ui,
                        "osu!stable",
                        &mut self.folders.stable_dir,
                        &mut self.config.paths.stable_dir,
                        "Auto-detected osu!stable folder",
                    ) {
                        self.config.paths.songs_dir = None;
                        self.config.paths.skins_dir = None;
                        self.folders.dirty = true;
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(RichText::new("Options").size(12.5).strong().color(VIOLET));
                    ui.add_space(6.0);

                    setting_switch_row(
                        ui,
                        Id::new("opt_skip_existing"),
                        &mut self.config.beatmaps.skip_existing,
                        "Skip already installed beatmaps",
                        PINK,
                    );
                    ui.add_space(6.0);

                    setting_switch_row(
                        ui,
                        Id::new("opt_no_video"),
                        &mut self.config.beatmaps.no_video,
                        "Exclude beatmap videos",
                        PINK,
                    );
                    ui.add_space(6.0);

                    setting_switch_row(
                        ui,
                        Id::new("opt_export_osk"),
                        &mut self.config.skins.export_as_osk,
                        "Save .osk copies of skins",
                        VIOLET,
                    );
                });

                ui.add_space(14.0);

                ui.horizontal(|ui| {
                    let save_btn = ui.add_enabled(
                        !self.is_migrating,
                        egui::Button::new(
                            RichText::new("Save")
                                .size(13.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(PINK)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(vec2(84.0, 30.0)),
                    );
                    if save_btn.clicked() {
                        self.save_settings();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let logs_label = if self.show_logs {
                            format!("Hide Logs ({})", self.logs.len())
                        } else {
                            format!("Logs ({})", self.logs.len())
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(logs_label).size(12.0).color(TEXT_MUTED),
                                )
                                .fill(CARD_OFF_BG)
                                .stroke(Stroke::new(1.0_f32, CARD_OFF_BORDER))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(vec2(88.0, 30.0)),
                            )
                            .clicked()
                        {
                            self.show_logs = !self.show_logs;
                        }
                    });
                });

                if self.show_logs {
                    ui.add_space(10.0);
                    egui::Frame::NONE
                        .fill(HEADER_BG)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(130.0)
                                .auto_shrink([false, false])
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    if self.logs.is_empty() {
                                        ui.label(
                                            RichText::new("No log entries yet.")
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        );
                                    } else {
                                        for line in &self.logs {
                                            ui.label(
                                                RichText::new(line)
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(TEXT_PRIMARY),
                                            );
                                        }
                                    }
                                });
                        });
                }
            });

        self.show_settings = open;
    }
}

/// Large osu!lazer-style clickable toggle card with accent border, icon badge, and pill switch.
#[allow(clippy::too_many_arguments)]
fn migration_toggle_card(
    ui: &mut Ui,
    id: Id,
    enabled: &mut bool,
    interactive: bool,
    accent: Color32,
    on_bg: Color32,
    on_bg_hover: Color32,
    icon: egui::ImageSource<'_>,
    title: &str,
    subtitle: &str,
) {
    let desired = vec2(ui.available_width(), 94.0);
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if interactive && response.clicked() {
        *enabled = !*enabled;
    }

    let hovered = interactive && response.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let bg = match (*enabled, hovered) {
        (true, true) => on_bg_hover,
        (true, false) => on_bg,
        (false, true) => CARD_OFF_HOVER,
        (false, false) => CARD_OFF_BG,
    };
    let border = if *enabled {
        Stroke::new(2.0_f32, accent)
    } else if hovered {
        Stroke::new(1.5_f32, CARD_OFF_BORDER.gamma_multiply(1.3))
    } else {
        Stroke::new(1.5_f32, CARD_OFF_BORDER)
    };

    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(14),
        bg,
        border,
        egui::StrokeKind::Inside,
    );

    // Left icon badge (48x48)
    let badge_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 42.0, rect.center().y),
        vec2(48.0, 48.0),
    );
    let badge_fill = if *enabled {
        accent.gamma_multiply(0.22)
    } else {
        Color32::from_rgb(42, 42, 56)
    };
    painter.rect_filled(badge_rect, CornerRadius::same(12), badge_fill);

    let icon_rect = egui::Rect::from_center_size(badge_rect.center(), vec2(26.0, 26.0));
    let icon_tint = if *enabled { accent } else { TEXT_MUTED };
    egui::Image::new(icon)
        .tint(icon_tint)
        .paint_at(ui, icon_rect);

    // Right chunky osu! pill switch (58x32)
    let switch_size = vec2(58.0, 32.0);
    let switch_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 48.0, rect.center().y),
        switch_size,
    );
    draw_pill_switch(ui, id.with("sw"), switch_rect, *enabled, accent);

    // Middle title & subtitle drawn via painter so layout cursor stays exact
    let text_left = badge_rect.right() + 16.0;
    let title_color = if *enabled { TEXT_PRIMARY } else { TEXT_MUTED };
    let sub_color = if *enabled {
        Color32::from_rgb(196, 196, 214)
    } else {
        Color32::from_rgb(122, 122, 144)
    };

    painter.text(
        egui::pos2(text_left, rect.center().y - 12.0),
        Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(20.0),
        title_color,
    );
    painter.text(
        egui::pos2(text_left, rect.center().y + 14.0),
        Align2::LEFT_CENTER,
        subtitle,
        egui::FontId::proportional(13.0),
        sub_color,
    );
}

/// Compact full-row toggle switch used inside the Settings popup.
fn setting_switch_row(ui: &mut Ui, id: Id, value: &mut bool, label: &str, accent: Color32) {
    let desired = vec2(ui.available_width(), 30.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    if response.clicked() {
        *value = !*value;
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(8),
            Color32::from_rgba_unmultiplied(255, 255, 255, 10),
        );
    }

    let switch_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 24.0, rect.center().y),
        vec2(42.0, 22.0),
    );
    draw_pill_switch(ui, id, switch_rect, *value, accent);

    let color = if *value { TEXT_PRIMARY } else { TEXT_MUTED };
    ui.painter().text(
        egui::pos2(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        color,
    );
}

/// Draws a smooth animated pill toggle switch.
fn draw_pill_switch(ui: &Ui, id: Id, rect: egui::Rect, on: bool, accent: Color32) {
    let t = ui.ctx().animate_bool_responsive(id, on);
    let radius = rect.height() * 0.5;
    let track_color = Color32::from_rgb(
        lerp_u8(SWITCH_OFF_TRACK.r(), accent.r(), t),
        lerp_u8(SWITCH_OFF_TRACK.g(), accent.g(), t),
        lerp_u8(SWITCH_OFF_TRACK.b(), accent.b(), t),
    );

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(radius as u8), track_color);

    let pad = 3.5;
    let knob_r = (rect.height() * 0.5) - pad;
    let x = egui::lerp(
        (rect.left() + pad + knob_r)..=(rect.right() - pad - knob_r),
        t,
    );
    let knob_color = Color32::from_rgb(
        lerp_u8(SWITCH_OFF_KNOB.r(), 255, t),
        lerp_u8(SWITCH_OFF_KNOB.g(), 255, t),
        lerp_u8(SWITCH_OFF_KNOB.b(), 255, t),
    );
    painter.circle_filled(egui::pos2(x, rect.center().y), knob_r, knob_color);
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Slim rounded progress bar with osu! pink fill.
fn draw_progress_bar(ui: &mut Ui, fraction: f32, active: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(36, 36, 48));

    let fill_frac = fraction.clamp(0.0, 1.0);
    if fill_frac > 0.0 {
        let fill_w = (rect.width() * fill_frac).max(8.0);
        let fill_rect =
            egui::Rect::from_min_size(rect.min, vec2(fill_w.min(rect.width()), rect.height()));
        let color = if active { PINK } else { VIOLET };
        painter.rect_filled(fill_rect, CornerRadius::same(4), color);
    }
}

/// Folder path row inside Settings using a persistent String buffer so spaces work freely.
fn render_folder_row(
    ui: &mut Ui,
    label: &str,
    buffer: &mut String,
    path_opt: &mut Option<PathBuf>,
    hint: &str,
) -> bool {
    let mut changed = false;
    ui.label(RichText::new(label).size(12.5).color(TEXT_PRIMARY));
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let btn_width = 74.0;
        let input_width = (ui.available_width() - btn_width - 8.0).max(120.0);

        let resp = ui.add_sized(
            vec2(input_width, 26.0),
            egui::TextEdit::singleline(buffer).hint_text(hint),
        );
        if resp.changed() {
            let trimmed = buffer.trim();
            *path_opt = if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            };
            changed = true;
        }

        if ui
            .add_sized(
                vec2(btn_width, 26.0),
                egui::Button::new(RichText::new("Browse…").size(12.0))
                    .fill(CARD_OFF_BG)
                    .stroke(Stroke::new(1.0_f32, CARD_OFF_BORDER))
                    .corner_radius(CornerRadius::same(6)),
            )
            .clicked()
        {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                *buffer = folder.to_string_lossy().into_owned();
                *path_opt = Some(folder);
                changed = true;
            }
        }
    });
    changed
}
