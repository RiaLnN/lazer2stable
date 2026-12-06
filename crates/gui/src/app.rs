//! Main application state and rendering loop for egui.

use crate::icons::*;
use crossbeam_channel::{Receiver, Sender};
use egui::{vec2, Color32, ProgressBar, RichText, Ui};
use lazer2stable_core::beatmaps::{
    assemble_local_osz, extract_to_songs, installed_in_stable, open_in_stable,
};
use lazer2stable_core::bridge::{fetch_beatmaps, fetch_skins};
use lazer2stable_core::config::Config;
use lazer2stable_core::detector;
use lazer2stable_core::downloader::{create_http_client, download_beatmap_cancellable};
use lazer2stable_core::models::{BeatmapSetDump, SkinDump};
use lazer2stable_core::skins::{export_skin_as, unique_sanitized_name};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tokio::sync::Semaphore;

const APP_LOGO: egui::ImageSource<'static> = egui::include_image!("../../../docs/logo-64.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Beatmaps,
    Skins,
    Settings,
}

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Status(String),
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
    BeatmapsLoaded(Vec<BeatmapSetDump>),
    ScanComplete {
        skins_ok: bool,
        beatmaps_ok: bool,
    },
}

/// Editable text buffers for Settings path inputs so typing spaces is never clobbered.
struct PathInputs {
    lazer_dir: String,
    realm_path: String,
    stable_dir: String,
    songs_dir: String,
    skins_dir: String,
}

impl PathInputs {
    fn from_config(config: &Config) -> Self {
        let to_str = |opt: &Option<PathBuf>| {
            opt.as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Self {
            lazer_dir: to_str(&config.paths.lazer_dir),
            realm_path: to_str(&config.paths.realm_path),
            stable_dir: to_str(&config.paths.stable_dir),
            songs_dir: to_str(&config.paths.songs_dir),
            skins_dir: to_str(&config.paths.skins_dir),
        }
    }
}

pub struct Lazer2StableApp {
    config: Config,
    config_path: PathBuf,
    path_inputs: PathInputs,
    active_tab: ActiveTab,

    // Loaded library items
    skins: Vec<SkinDump>,
    selected_skins: HashSet<String>,
    beatmaps: Vec<BeatmapSetDump>,
    is_scanning: bool,

    // Migration execution state
    is_migrating: bool,
    cancel_flag: Arc<AtomicBool>,
    progress_current: usize,
    progress_total: usize,
    status_text: String,
    logs: Vec<String>,
    show_logs: bool,

    // Channels
    event_tx: Sender<WorkerEvent>,
    event_rx: Receiver<WorkerEvent>,
}

impl Lazer2StableApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Install SVG and image loaders for egui
        egui_extras::install_image_loaders(&cc.egui_ctx);

        // Configure dark theme once at startup
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(24, 24, 31);
        visuals.window_fill = Color32::from_rgb(28, 28, 36);
        visuals.override_text_color = Some(Color32::from_rgb(230, 230, 240));
        cc.egui_ctx.set_visuals(visuals);

        let config_path = PathBuf::from("config.toml");
        let config = Config::load_or_default(&config_path).unwrap_or_default();
        let path_inputs = PathInputs::from_config(&config);

        let (event_tx, event_rx) = crossbeam_channel::unbounded();

        let mut app = Self {
            config,
            config_path,
            path_inputs,
            active_tab: ActiveTab::Beatmaps,
            skins: Vec::new(),
            selected_skins: HashSet::new(),
            beatmaps: Vec::new(),
            is_scanning: false,
            is_migrating: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            progress_current: 0,
            progress_total: 0,
            status_text: "Ready to migrate".to_string(),
            logs: Vec::new(),
            show_logs: false,
            event_tx,
            event_rx,
        };

        // Trigger initial background scan
        app.trigger_scan();
        app
    }

    /// Triggers background scan of skins and beatmaps from client.realm.
    pub fn trigger_scan(&mut self) {
        if self.is_scanning || self.is_migrating {
            return;
        }

        self.is_scanning = true;
        self.status_text = "Scanning client.realm...".to_string();

        let tx = self.event_tx.clone();
        let config = self.config.clone();

        thread::spawn(move || {
            let (lazer_dir, realm_path) = config.paths.resolve_lazer_paths();
            let Some(lazer_dir) = lazer_dir else {
                let _ = tx.send(WorkerEvent::Error(
                    "Could not locate osu!lazer directory".to_string(),
                ));
                return;
            };

            let realm_path = realm_path.unwrap_or_else(|| detector::default_realm_path(&lazer_dir));

            if !realm_path.is_file() {
                let _ = tx.send(WorkerEvent::Error(format!(
                    "client.realm not found at {}",
                    realm_path.display()
                )));
                return;
            }

            let bridge_bin = config.paths.bridge_binary.as_deref();

            // 1. Fetch skins
            let skins_ok = match fetch_skins(&realm_path, bridge_bin) {
                Ok(skins) => {
                    let _ = tx.send(WorkerEvent::Log(format!(
                        "Found {} custom skins in realm",
                        skins.len()
                    )));
                    let _ = tx.send(WorkerEvent::SkinsLoaded(skins));
                    true
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Log(format!("Failed to scan skins: {}", e)));
                    false
                }
            };

            // 2. Fetch beatmaps
            let beatmaps_ok = match fetch_beatmaps(&realm_path, bridge_bin) {
                Ok(beatmaps) => {
                    let _ = tx.send(WorkerEvent::Log(format!(
                        "Found {} online beatmap sets in realm",
                        beatmaps.len()
                    )));
                    let _ = tx.send(WorkerEvent::BeatmapsLoaded(beatmaps));
                    true
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Log(format!("Failed to scan beatmaps: {}", e)));
                    false
                }
            };

            let _ = tx.send(WorkerEvent::ScanComplete {
                skins_ok,
                beatmaps_ok,
            });
        });
    }

    /// Starts the migration process in a background thread.
    pub fn start_migration(&mut self) {
        if self.is_migrating || self.is_scanning {
            return;
        }

        self.is_migrating = true;
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.progress_current = 0;
        self.progress_total = 0;
        self.status_text = "Starting migration...".to_string();

        let tx = self.event_tx.clone();
        let cancel = self.cancel_flag.clone();
        let config = self.config.clone();
        let selected_skin_ids = self.selected_skins.clone();
        let skins_to_export: Vec<SkinDump> = self
            .skins
            .iter()
            .filter(|s| selected_skin_ids.contains(&s.id))
            .cloned()
            .collect();
        let beatmaps_to_export = self.beatmaps.clone();

        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build();

            let Ok(rt) = rt else {
                let _ = tx.send(WorkerEvent::Error(
                    "Failed to initialize async runtime".to_string(),
                ));
                return;
            };

            rt.block_on(async {
                let (lazer_dir, _) = config.paths.resolve_lazer_paths();
                let (stable_dir, songs_dir, skins_dir) = config.paths.resolve_stable_paths();

                let Some(lazer_dir) = lazer_dir else {
                    let _ = tx.send(WorkerEvent::Error(
                        "osu!lazer directory not found".to_string(),
                    ));
                    return;
                };

                let files_dir = lazer_dir.join("files");
                let stable_exe = stable_dir.as_deref().map(detector::default_stable_exe);

                let total_succeeded = Arc::new(AtomicUsize::new(0));
                let total_failed = Arc::new(AtomicUsize::new(0));

                // 1. Migrate Skins
                if config.skins.enabled && !skins_to_export.is_empty() {
                    let _ = tx.send(WorkerEvent::Status("Migrating skins...".to_string()));
                    if config.skins.unpack_to_stable && skins_dir.is_none() {
                        let _ = tx.send(WorkerEvent::Log(
                            "Warning: unpack_to_stable is enabled, but osu!stable Skins directory is not set; skipping unpack.".to_string(),
                        ));
                    }

                    let total_skins = skins_to_export.len();
                    let osk_export_dir = config.paths.cache_dir.join("skins");
                    let mut used_skin_names = HashSet::new();

                    for (idx, skin) in skins_to_export.into_iter().enumerate() {
                        if cancel.load(Ordering::SeqCst) {
                            let _ = tx
                                .send(WorkerEvent::Log("Migration cancelled by user.".to_string()));
                            break;
                        }

                        let unique_name =
                            unique_sanitized_name(&skin.name, &mut used_skin_names);
                        let osk_path = if config.skins.export_as_osk {
                            Some(osk_export_dir.join(format!("{unique_name}.osk")))
                        } else {
                            None
                        };

                        let target_skins = if config.skins.unpack_to_stable {
                            skins_dir.as_deref()
                        } else {
                            None
                        };

                        match export_skin_as(
                            &skin,
                            &unique_name,
                            &files_dir,
                            osk_path.as_deref(),
                            target_skins,
                        ) {
                            Ok(()) => {
                                total_succeeded.fetch_add(1, Ordering::SeqCst);
                                let _ = tx.send(WorkerEvent::Log(format!(
                                    "Exported skin: {}",
                                    skin.name
                                )));
                            }
                            Err(e) => {
                                total_failed.fetch_add(1, Ordering::SeqCst);
                                let _ = tx.send(WorkerEvent::Log(format!(
                                    "Error exporting skin {}: {:#}",
                                    skin.name, e
                                )));
                            }
                        }

                        let _ = tx.send(WorkerEvent::Progress {
                            current: idx + 1,
                            total: total_skins,
                            item_name: format!("Skin: {}", skin.name),
                        });
                    }
                }

                // 2. Migrate Beatmaps
                if config.beatmaps.enabled
                    && !beatmaps_to_export.is_empty()
                    && !cancel.load(Ordering::SeqCst)
                {
                    let open_mode = match config.beatmaps.delivery_mode.as_str() {
                        "open" => true,
                        "extract" => false,
                        other => {
                            let _ = tx.send(WorkerEvent::Error(format!(
                                "Unknown delivery mode: {other}"
                            )));
                            return;
                        }
                    };

                    if !open_mode && songs_dir.is_none() {
                        let _ = tx.send(WorkerEvent::Error(
                            "Songs directory not specified".to_string(),
                        ));
                        return;
                    }

                    let http_client = match config.beatmaps.source_mode.as_str() {
                        "local" => None,
                        "network" => match create_http_client(config.beatmaps.osu_session.as_deref()) {
                            Ok(c) => Some(c),
                            Err(e) => {
                                let _ = tx.send(WorkerEvent::Error(format!(
                                    "Failed to build HTTP client: {}",
                                    e
                                )));
                                return;
                            }
                        },
                        other => {
                            let _ = tx.send(WorkerEvent::Error(format!(
                                "Unknown source mode: {other}"
                            )));
                            return;
                        }
                    };

                    let _ = tx.send(WorkerEvent::Status("Migrating beatmaps...".to_string()));

                    let mut beatmaps = beatmaps_to_export;
                    if config.beatmaps.skip_existing {
                        if let Some(ref s_dir) = songs_dir {
                            let existing = installed_in_stable(s_dir);
                            beatmaps.retain(|b| !existing.contains(&b.online_id));
                        }
                    }

                    let total_maps = beatmaps.len();
                    let mode_label = if http_client.is_some() {
                        "download/extract"
                    } else {
                        "assemble locally"
                    };
                    let _ = tx.send(WorkerEvent::Log(format!(
                        "Beatmaps to {mode_label}: {total_maps}"
                    )));

                    if total_maps > 0 {
                        let _ = tx.send(WorkerEvent::Progress {
                            current: 0,
                            total: total_maps,
                            item_name: "Starting beatmaps...".to_string(),
                        });

                        let semaphore =
                            Arc::new(Semaphore::new(config.beatmaps.concurrency.max(1)));
                        let cache_dir = config.paths.cache_dir.join("osz");
                        let sources = config.beatmaps.sources.clone();
                        let no_video = config.beatmaps.no_video;
                        let completed = Arc::new(AtomicUsize::new(0));

                        let mut tasks = Vec::with_capacity(total_maps);

                        for set in beatmaps {
                            let sem = semaphore.clone();
                            let client = http_client.clone();
                            let c_dir = cache_dir.clone();
                            let songs_path = songs_dir.clone();
                            let stable_exe = stable_exe.clone();
                            let files_dir = files_dir.clone();
                            let srcs = sources.clone();
                            let tx = tx.clone();
                            let cancel = cancel.clone();
                            let succ = total_succeeded.clone();
                            let fail = total_failed.clone();
                            let done_counter = completed.clone();

                            let task = tokio::spawn(async move {
                                let _permit = sem
                                    .acquire()
                                    .await
                                    .expect("migration semaphore is never closed");

                                if cancel.load(Ordering::SeqCst) {
                                    return;
                                }

                                let id = set.online_id;
                                let label = format!("{} - {}", set.artist, set.title);

                                let archive = if let Some(client) = client {
                                    download_beatmap_cancellable(
                                        &client,
                                        id,
                                        &srcs,
                                        no_video,
                                        &c_dir,
                                        3,
                                        Some(&cancel),
                                    )
                                    .await
                                } else {
                                    let set_clone = set.clone();
                                    match tokio::task::spawn_blocking(move || {
                                        assemble_local_osz(&set_clone, &files_dir, &c_dir, no_video)
                                    })
                                    .await
                                    {
                                        Ok(res) => res,
                                        Err(err) => Err(anyhow::anyhow!(
                                            "Local assembly task failed: {err}"
                                        )),
                                    }
                                };

                                if cancel.load(Ordering::SeqCst) {
                                    return;
                                }

                                match archive {
                                    Ok(osz_path) => {
                                        let deliver_res = if open_mode {
                                            open_in_stable(&osz_path, stable_exe.as_deref())
                                        } else if let Some(s_path) = songs_path {
                                            match tokio::task::spawn_blocking(move || {
                                                extract_to_songs(&osz_path, &s_path, id)
                                            })
                                            .await
                                            {
                                                Ok(res) => res.map(|_| ()),
                                                Err(err) => Err(anyhow::anyhow!(
                                                    "Extraction task failed: {err}"
                                                )),
                                            }
                                        } else {
                                            Err(anyhow::anyhow!("Songs directory not specified"))
                                        };

                                        match deliver_res {
                                            Ok(()) => {
                                                succ.fetch_add(1, Ordering::SeqCst);
                                            }
                                            Err(e) => {
                                                fail.fetch_add(1, Ordering::SeqCst);
                                                let _ = tx.send(WorkerEvent::Log(format!(
                                                    "Failed to deliver beatmap set {id}: {e:#}"
                                                )));
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        fail.fetch_add(1, Ordering::SeqCst);
                                        let _ = tx.send(WorkerEvent::Log(format!(
                                            "Failed for set {id}: {err:#}"
                                        )));
                                    }
                                }

                                let finished = done_counter.fetch_add(1, Ordering::SeqCst) + 1;
                                let _ = tx.send(WorkerEvent::Progress {
                                    current: finished,
                                    total: total_maps,
                                    item_name: label,
                                });
                            });
                            tasks.push(task);
                        }

                        for t in tasks {
                            if let Err(err) = t.await {
                                total_failed.fetch_add(1, Ordering::SeqCst);
                                let _ = tx.send(WorkerEvent::Log(format!(
                                    "Beatmap task panicked: {err}"
                                )));
                            }
                        }
                    }
                }

                let _ = tx.send(WorkerEvent::Done {
                    succeeded: total_succeeded.load(Ordering::SeqCst),
                    failed: total_failed.load(Ordering::SeqCst),
                    cancelled: cancel.load(Ordering::SeqCst),
                });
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

    /// Processes incoming worker events.
    fn drain_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                WorkerEvent::Status(msg) => {
                    self.status_text = msg;
                }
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
                    self.status_text = format!("{}/{} - {}", current, total, item_name);
                }
                WorkerEvent::Done {
                    succeeded,
                    failed,
                    cancelled,
                } => {
                    self.is_migrating = false;
                    let summary = if cancelled {
                        format!("Cancelled. Succeeded: {}, Failed: {}", succeeded, failed)
                    } else {
                        format!("Finished! Succeeded: {}, Failed: {}", succeeded, failed)
                    };
                    self.status_text = summary.clone();
                    self.logs.push(summary);
                }
                WorkerEvent::Error(err) => {
                    self.is_migrating = false;
                    self.is_scanning = false;
                    self.status_text = format!("Error: {}", err);
                    self.logs.push(format!("ERROR: {}", err));
                }
                WorkerEvent::SkinsLoaded(skins) => {
                    self.selected_skins = skins.iter().map(|s| s.id.clone()).collect();
                    self.skins = skins;
                }
                WorkerEvent::BeatmapsLoaded(beatmaps) => {
                    self.beatmaps = beatmaps;
                }
                WorkerEvent::ScanComplete {
                    skins_ok,
                    beatmaps_ok,
                } => {
                    self.is_scanning = false;
                    self.status_text = match (skins_ok, beatmaps_ok) {
                        (true, true) => "Library scanned successfully".to_string(),
                        (false, false) => "Scan failed (see logs for details)".to_string(),
                        _ => "Scan finished with warnings (see logs)".to_string(),
                    };
                }
            }
        }
    }
}

impl eframe::App for Lazer2StableApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        // Poll at ~20 Hz while background tasks are active instead of uncapped 100% CPU spinning
        if self.is_migrating || self.is_scanning {
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        egui::TopBottomPanel::top("header_panel")
            .frame(egui::Frame::side_top_panel(&ctx.style()).fill(Color32::from_rgb(20, 20, 26)))
            .show(ctx, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(APP_LOGO).fit_to_exact_size(vec2(24.0, 24.0)));
                    ui.heading(
                        RichText::new("lazer2stable")
                            .strong()
                            .color(Color32::from_rgb(255, 102, 170)),
                    );
                    ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).weak());

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.is_scanning {
                            ui.spinner();
                            ui.label("Scanning...");
                        } else {
                            let rescan_btn = ui.add_enabled(
                                !self.is_migrating,
                                egui::Button::new("Rescan Library"),
                            );
                            if rescan_btn.clicked() {
                                self.trigger_scan();
                            }
                        }
                    });
                });
                ui.add_space(8.0);

                // Tab Buttons with tinted SVG icons
                ui.horizontal(|ui| {
                    let beatmaps_label = format!("Beatmaps ({})", self.beatmaps.len());
                    let skins_label = format!("Skins ({})", self.skins.len());

                    tab_button(
                        ui,
                        &mut self.active_tab,
                        ActiveTab::Beatmaps,
                        ICON_BEATMAPS,
                        &beatmaps_label,
                    );
                    tab_button(
                        ui,
                        &mut self.active_tab,
                        ActiveTab::Skins,
                        ICON_SKINS,
                        &skins_label,
                    );
                    tab_button(
                        ui,
                        &mut self.active_tab,
                        ActiveTab::Settings,
                        ICON_SETTINGS,
                        "Settings",
                    );
                });
                ui.add_space(4.0);
            });

        // Bottom status and action bar
        egui::TopBottomPanel::bottom("bottom_bar")
            .frame(egui::Frame::side_top_panel(&ctx.style()).fill(Color32::from_rgb(20, 20, 26)))
            .show(ctx, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if self.is_migrating {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Cancel")
                                        .color(Color32::from_rgb(255, 80, 80))
                                        .strong()
                                        .size(13.0),
                                )
                                .min_size(vec2(130.0, 32.0)),
                            )
                            .clicked()
                        {
                            self.cancel_migration();
                        }
                    } else {
                        let btn = ui.add_enabled(
                            !self.is_scanning,
                            egui::Button::new(RichText::new("Start Migration").strong().size(13.0))
                                .fill(Color32::from_rgb(255, 102, 170))
                                .min_size(vec2(130.0, 32.0)),
                        );
                        if btn.clicked() {
                            self.start_migration();
                        }
                    }

                    let right_reserved = 95.0;
                    let center_width = (ui.available_width() - right_reserved).max(80.0);

                    ui.allocate_ui_with_layout(
                        vec2(center_width, 32.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.label(RichText::new(&self.status_text).strong().size(12.0));
                            let fraction = if self.progress_total > 0 {
                                (self.progress_current as f32 / self.progress_total as f32)
                                    .clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            ui.add(ProgressBar::new(fraction).show_percentage());
                        },
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let log_btn_text = if self.show_logs {
                            "Hide Logs"
                        } else {
                            "Show Logs"
                        };
                        if ui.button(log_btn_text).clicked() {
                            self.show_logs = !self.show_logs;
                        }
                    });
                });
                ui.add_space(8.0);

                if self.show_logs {
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.logs {
                                ui.label(RichText::new(line).monospace().size(11.0));
                            }
                        });
                    ui.add_space(4.0);
                }
            });

        // Central tab content with responsive vertical scrolling
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    match self.active_tab {
                        ActiveTab::Beatmaps => self.render_beatmaps_tab(ui),
                        ActiveTab::Skins => self.render_skins_tab(ui),
                        ActiveTab::Settings => self.render_settings_tab(ui),
                    }
                });
        });
    }
}

fn tab_button(
    ui: &mut Ui,
    active: &mut ActiveTab,
    tab: ActiveTab,
    icon: egui::ImageSource<'_>,
    label: &str,
) {
    let is_selected = *active == tab;
    let color = if is_selected {
        Color32::from_rgb(255, 102, 170)
    } else {
        Color32::from_rgb(170, 170, 185)
    };
    let text = if is_selected {
        RichText::new(label).strong().color(color)
    } else {
        RichText::new(label).color(color)
    };

    let btn = ui.add(
        egui::Button::image_and_text(
            egui::Image::new(icon)
                .tint(color)
                .fit_to_exact_size(vec2(16.0, 16.0)),
            text,
        )
        .min_size(vec2(120.0, 28.0)),
    );
    if btn.clicked() {
        *active = tab;
    }
}

impl Lazer2StableApp {
    fn render_beatmaps_tab(&mut self, ui: &mut Ui) {
        ui.heading("Beatmaps Migration");
        ui.add_space(6.0);

        ui.checkbox(
            &mut self.config.beatmaps.enabled,
            "Enable beatmap migration",
        );
        ui.add_space(8.0);

        // Dim and disable settings when beatmap migration is toggled off
        ui.add_enabled_ui(self.config.beatmaps.enabled, |ui| {
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Import Method").strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(
                        &mut self.config.beatmaps.source_mode,
                        "network".to_string(),
                        "Download via online mirrors (recommended)",
                    );
                    ui.radio_value(
                        &mut self.config.beatmaps.source_mode,
                        "local".to_string(),
                        "Assemble offline from lazer cache",
                    );
                });
                ui.add_space(8.0);

                ui.label(RichText::new("Delivery Target").strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(
                        &mut self.config.beatmaps.delivery_mode,
                        "extract".to_string(),
                        "Extract directly to Songs/ folder (fast)",
                    );
                    ui.radio_value(
                        &mut self.config.beatmaps.delivery_mode,
                        "open".to_string(),
                        "Launch each .osz with osu!.exe",
                    );
                });
            });

            ui.add_space(10.0);

            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Optimization Filters").strong());
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.config.beatmaps.skip_existing,
                    "Skip beatmaps already installed in stable Songs/",
                );
                ui.checkbox(
                    &mut self.config.beatmaps.no_video,
                    "Exclude video tracks (saves bandwidth and disk space)",
                );
            });

            ui.add_space(10.0);
            ui.label(format!(
                "Online beatmap sets found in lazer: {}",
                self.beatmaps.len()
            ));
        });
    }

    fn render_skins_tab(&mut self, ui: &mut Ui) {
        ui.heading("Skins Migration");
        ui.add_space(6.0);

        ui.checkbox(
            &mut self.config.skins.enabled,
            "Enable custom skins migration",
        );
        ui.add_space(8.0);

        // Dim and disable settings when skin migration is toggled off
        ui.add_enabled_ui(self.config.skins.enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut self.config.skins.unpack_to_stable,
                    "Unpack directly to stable Skins/ folder",
                );
                ui.checkbox(
                    &mut self.config.skins.export_as_osk,
                    "Save packaged .osk archive to exports",
                );
            });

            ui.add_space(8.0);

            ui.horizontal_wrapped(|ui| {
                if ui.button("Select All").clicked() {
                    self.selected_skins = self.skins.iter().map(|s| s.id.clone()).collect();
                }
                if ui.button("Deselect All").clicked() {
                    self.selected_skins.clear();
                }
                ui.label(format!(
                    "Selected {} of {} skin(s)",
                    self.selected_skins.len(),
                    self.skins.len()
                ));
            });

            ui.separator();

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(ui.available_height().max(180.0))
                .show(ui, |ui| {
                    if self.skins.is_empty() {
                        ui.label("No custom skins detected in client.realm.");
                    } else {
                        for skin in &self.skins {
                            let mut is_checked = self.selected_skins.contains(&skin.id);
                            ui.horizontal_wrapped(|ui| {
                                if ui.checkbox(&mut is_checked, "").changed() {
                                    if is_checked {
                                        self.selected_skins.insert(skin.id.clone());
                                    } else {
                                        self.selected_skins.remove(&skin.id);
                                    }
                                }
                                ui.label(RichText::new(&skin.name).strong());
                                ui.label(
                                    RichText::new(format!("({} files)", skin.files.len())).weak(),
                                );
                                if !skin.creator.is_empty() {
                                    ui.label(
                                        RichText::new(format!("by {}", skin.creator))
                                            .italics()
                                            .weak(),
                                    );
                                }
                            });
                        }
                    }
                });
        });
    }

    fn render_settings_tab(&mut self, ui: &mut Ui) {
        ui.heading("Settings & Path Configuration");
        ui.add_space(8.0);

        let lazer_changed = render_path_field(
            ui,
            "Lazer Directory:",
            &mut self.path_inputs.lazer_dir,
            &mut self.config.paths.lazer_dir,
            "Root folder of osu!lazer containing client.realm and files/",
            false,
        );
        if lazer_changed {
            // Keep realm_path synced with the newly chosen lazer_dir unless the user overrides it below.
            self.config.paths.realm_path = None;
            self.path_inputs.realm_path.clear();
        }
        ui.add_space(6.0);

        render_path_field(
            ui,
            "Realm Database (optional):",
            &mut self.path_inputs.realm_path,
            &mut self.config.paths.realm_path,
            "Defaults to <Lazer Directory>/client.realm",
            true,
        );
        ui.add_space(6.0);

        let stable_changed = render_path_field(
            ui,
            "Stable Directory:",
            &mut self.path_inputs.stable_dir,
            &mut self.config.paths.stable_dir,
            "Root folder of osu!stable containing osu!.exe",
            false,
        );
        if stable_changed {
            self.config.paths.songs_dir = None;
            self.path_inputs.songs_dir.clear();
            self.config.paths.skins_dir = None;
            self.path_inputs.skins_dir.clear();
        }
        ui.add_space(6.0);

        render_path_field(
            ui,
            "Songs Folder (optional):",
            &mut self.path_inputs.songs_dir,
            &mut self.config.paths.songs_dir,
            "Defaults to <Stable Directory>/Songs",
            false,
        );
        ui.add_space(6.0);

        render_path_field(
            ui,
            "Skins Folder (optional):",
            &mut self.path_inputs.skins_dir,
            &mut self.config.paths.skins_dir,
            "Defaults to <Stable Directory>/Skins",
            false,
        );

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.label("Network Concurrency:");
            ui.add(egui::Slider::new(
                &mut self.config.beatmaps.concurrency,
                1..=16,
            ));
        });

        ui.add_space(14.0);

        if ui
            .button(RichText::new("Save Configuration").strong())
            .clicked()
        {
            if let Err(e) = self.config.save(&self.config_path) {
                self.status_text = format!("Failed to save config: {}", e);
            } else {
                self.status_text = "Configuration saved to config.toml".to_string();
            }
        }
    }
}

/// Renders a path input row using a persistent `String` buffer so spaces can be typed freely.
/// Returns `true` if the path was changed by the user.
fn render_path_field(
    ui: &mut Ui,
    label: &str,
    buffer: &mut String,
    path_opt: &mut Option<PathBuf>,
    hint: &str,
    pick_file: bool,
) -> bool {
    let mut changed = false;
    ui.label(RichText::new(label).strong());
    ui.horizontal(|ui| {
        let btn_width = 85.0;
        let input_width = (ui.available_width() - btn_width - 8.0).max(120.0);

        let resp = ui.add_sized(
            vec2(input_width, 24.0),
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
            .add_sized(vec2(btn_width, 24.0), egui::Button::new("Browse..."))
            .clicked()
        {
            let picked = if pick_file {
                rfd::FileDialog::new()
                    .add_filter("Realm database", &["realm"])
                    .pick_file()
            } else {
                rfd::FileDialog::new().pick_folder()
            };
            if let Some(path) = picked {
                *buffer = path.to_string_lossy().into_owned();
                *path_opt = Some(path);
                changed = true;
            }
        }
    });
    changed
}
