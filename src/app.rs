use crate::models::{
    AppSettings, DownloadStatus, DownloadTask, Format, HistoryEntry, InspectedTarget, Mp3Quality,
    Mp4Quality, SourceKind, ToolStatus, format_duration,
};
use crate::queue::{DownloadManager, QueueEvent};
use crate::storage::{load_history, load_settings, save_history, save_settings};
use crate::ytdlp::{
    check_tools, inspect_url, normalize_and_validate_url, open_in_explorer, resolve_output_dir,
};
use chrono::Local;
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::sync::mpsc;
use std::thread;

const BG_CANVAS: Color32 = Color32::from_rgb(13, 14, 18);
const BG_CARD: Color32 = Color32::from_rgb(21, 23, 30);
const BG_ELEVATED: Color32 = Color32::from_rgb(28, 31, 41);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(40, 44, 58);
const ACCENT: Color32 = Color32::from_rgb(225, 29, 72);
const ACCENT_MP4: Color32 = Color32::from_rgb(37, 99, 235);
const COLOR_OK: Color32 = Color32::from_rgb(16, 185, 129);
const COLOR_WARN: Color32 = Color32::from_rgb(245, 158, 11);
const COLOR_ERR: Color32 = Color32::from_rgb(239, 68, 68);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(243, 244, 246);
const TEXT_MUTED: Color32 = Color32::from_rgb(156, 163, 175);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Queue,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryFilter {
    All,
    Mp3,
    Mp4,
}

enum InspectResult {
    Preview(Result<InspectedTarget, String>),
    AutoEnqueue(Result<InspectedTarget, String>),
}

pub struct ExporterApp {
    settings: AppSettings,
    tools: ToolStatus,
    url_input: String,
    active_tab: ActiveTab,

    tasks: Vec<DownloadTask>,
    next_task_id: u64,
    manager: DownloadManager,
    ctx_registered: bool,

    history: Vec<HistoryEntry>,
    history_search: String,
    history_filter: HistoryFilter,

    inspected: Option<InspectedTarget>,
    inspecting: bool,
    inspect_rx: Option<mpsc::Receiver<InspectResult>>,
    tools_rx: Option<mpsc::Receiver<ToolStatus>>,

    banner: Option<(Color32, String)>,
}

impl ExporterApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_theme(&cc.egui_ctx);

        let settings = load_settings();
        let history = load_history();
        let next_task_id = history.iter().map(|h| h.id).max().unwrap_or(0) + 1;
        let manager = DownloadManager::new(settings.max_concurrent);
        manager.set_repaint_ctx(cc.egui_ctx.clone());

        let tools_rx = spawn_tool_check(cc.egui_ctx.clone());

        Self {
            settings,
            tools: ToolStatus::default(),
            url_input: String::new(),
            active_tab: ActiveTab::Queue,
            tasks: Vec::new(),
            next_task_id,
            manager,
            ctx_registered: true,
            history,
            history_search: String::new(),
            history_filter: HistoryFilter::All,
            inspected: None,
            inspecting: false,
            inspect_rx: None,
            tools_rx: Some(tools_rx),
            banner: None,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_task_id;
        self.next_task_id += 1;
        id
    }

    fn enqueue_single(
        &mut self,
        url: String,
        title: String,
        artist: Option<String>,
        source: SourceKind,
        playlist_name: Option<String>,
    ) {
        let id = self.alloc_id();
        let task = DownloadTask {
            id,
            url,
            title,
            artist,
            source,
            options: self.settings.to_download_options(),
            playlist_name,
            status: DownloadStatus::Queued,
            created_at: Local::now().format("%H:%M:%S").to_string(),
        };
        self.manager.enqueue(task.clone());
        self.tasks.insert(0, task);
    }

    fn start_inspect(&mut self, ctx: &egui::Context, auto_enqueue: bool) {
        let raw = self.url_input.trim().to_string();
        match normalize_and_validate_url(&raw) {
            Ok((normalized, source, has_playlist)) => {
                // Single track quick download: no need to block on --dump-single-json first.
                if auto_enqueue && (!has_playlist || !self.settings.include_playlist) {
                    let display_title = normalized.clone();
                    self.enqueue_single(normalized, display_title, None, source, None);
                    self.url_input.clear();
                    self.active_tab = ActiveTab::Queue;
                    self.banner = Some((COLOR_OK, "Agregado a la cola de descargas.".to_string()));
                    return;
                }

                let include_playlist = self.settings.include_playlist;
                let (tx, rx) = mpsc::channel();
                let repaint_ctx = ctx.clone();
                self.inspecting = true;
                self.banner = None;
                self.inspect_rx = Some(rx);

                thread::spawn(move || {
                    let res = inspect_url(&normalized, include_playlist);
                    let wrapped = if auto_enqueue {
                        InspectResult::AutoEnqueue(res)
                    } else {
                        InspectResult::Preview(res)
                    };
                    let _ = tx.send(wrapped);
                    repaint_ctx.request_repaint();
                });
            }
            Err(msg) => {
                self.banner = Some((COLOR_ERR, msg));
            }
        }
    }

    fn enqueue_inspected(&mut self, target: InspectedTarget) {
        let playlist_name = if target.is_playlist {
            Some(target.title.clone())
        } else {
            None
        };

        let mut added = 0usize;
        for entry in target.entries {
            if entry.selected && !entry.unavailable {
                self.enqueue_single(
                    entry.url,
                    entry.title,
                    entry.artist,
                    target.source,
                    playlist_name.clone(),
                );
                added += 1;
            }
        }

        if added > 0 {
            self.active_tab = ActiveTab::Queue;
            self.banner = Some((
                COLOR_OK,
                if added == 1 {
                    "1 elemento agregado a la cola.".to_string()
                } else {
                    format!("{added} elementos agregados a la cola.")
                },
            ));
        } else {
            self.banner = Some((COLOR_WARN, "No hay elementos seleccionados.".to_string()));
        }
    }

    fn poll_background(&mut self) {
        if let Some(rx) = &self.tools_rx
            && let Ok(status) = rx.try_recv()
        {
            self.tools = status;
            self.tools_rx = None;
        }

        if let Some(rx) = &self.inspect_rx
            && let Ok(result) = rx.try_recv()
        {
            self.inspecting = false;
            self.inspect_rx = None;
            match result {
                InspectResult::Preview(Ok(target)) => {
                    self.inspected = Some(target);
                }
                InspectResult::Preview(Err(err)) => {
                    self.banner = Some((COLOR_ERR, err));
                }
                InspectResult::AutoEnqueue(Ok(target)) => {
                    self.url_input.clear();
                    self.enqueue_inspected(target);
                }
                InspectResult::AutoEnqueue(Err(err)) => {
                    self.banner = Some((COLOR_ERR, err));
                }
            }
        }

        let events = self.manager.drain_events();
        let mut history_changed = false;

        for ev in events {
            match ev {
                QueueEvent::Started { id } => {
                    if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                        task.status = DownloadStatus::Starting;
                    }
                }
                QueueEvent::Title { id, title } => {
                    if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                        task.title = title;
                    }
                }
                QueueEvent::Progress {
                    id,
                    percent,
                    speed,
                    eta,
                } => {
                    if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                        task.status = DownloadStatus::Downloading {
                            percent,
                            speed,
                            eta,
                        };
                    }
                }
                QueueEvent::PostProcessing { id, stage } => {
                    if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                        task.status = DownloadStatus::PostProcessing(stage);
                    }
                }
                QueueEvent::Finished {
                    id,
                    result,
                    cancelled,
                } => {
                    if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                        if cancelled {
                            task.status = DownloadStatus::Cancelled;
                        } else {
                            let resolved_dir = resolve_output_dir(task);
                            match result {
                                Ok(file_path) => {
                                    task.status = DownloadStatus::Completed {
                                        file_path: file_path.clone(),
                                    };
                                    self.history.insert(
                                        0,
                                        HistoryEntry {
                                            id: task.id,
                                            url: task.url.clone(),
                                            title: task.title.clone(),
                                            artist: task.artist.clone(),
                                            source: task.source,
                                            format: task.options.format,
                                            quality_label: task
                                                .options
                                                .quality_short_label()
                                                .to_string(),
                                            file_path,
                                            output_dir: resolved_dir,
                                            completed_at: Local::now()
                                                .format("%Y-%m-%d %H:%M")
                                                .to_string(),
                                            success: true,
                                            error: None,
                                        },
                                    );
                                    history_changed = true;
                                }
                                Err(err) => {
                                    task.status = DownloadStatus::Failed(err.clone());
                                    self.history.insert(
                                        0,
                                        HistoryEntry {
                                            id: task.id,
                                            url: task.url.clone(),
                                            title: task.title.clone(),
                                            artist: task.artist.clone(),
                                            source: task.source,
                                            format: task.options.format,
                                            quality_label: task
                                                .options
                                                .quality_short_label()
                                                .to_string(),
                                            file_path: None,
                                            output_dir: resolved_dir,
                                            completed_at: Local::now()
                                                .format("%Y-%m-%d %H:%M")
                                                .to_string(),
                                            success: false,
                                            error: Some(err),
                                        },
                                    );
                                    history_changed = true;
                                }
                            }
                        }
                    }
                }
            }
        }

        if history_changed {
            save_history(&self.history);
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    pill(ui, "RUST", ACCENT);
                    ui.label(
                        RichText::new("YT Exporter")
                            .size(20.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                });
                ui.label(
                    RichText::new("YouTube & YouTube Music · MP3 con carátula/metadatos y MP4")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("↻")
                    .on_hover_text("Volver a comprobar yt-dlp y ffmpeg")
                    .clicked()
                {
                    self.tools_rx = Some(spawn_tool_check(ctx.clone()));
                }

                match &self.tools.ffmpeg_version {
                    Some(v) => status_pill(ui, &format!("ffmpeg {v}"), COLOR_OK),
                    None => status_pill(ui, "ffmpeg no encontrado", COLOR_ERR),
                }
                match &self.tools.ytdlp_version {
                    Some(v) => status_pill(ui, &format!("yt-dlp {v}"), COLOR_OK),
                    None => status_pill(ui, "yt-dlp no encontrado", COLOR_ERR),
                }
            });
        });
    }

    fn render_composer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut settings_dirty = false;

        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                let edit = egui::TextEdit::singleline(&mut self.url_input)
                    .hint_text("Pega una URL de YouTube o YouTube Music (canción, video, álbum o playlist)...")
                    .desired_width((ui.available_width() - 220.0).max(180.0))
                    .margin(Margin::symmetric(10, 8));
                let resp = ui.add(edit);
                let enter_pressed =
                    resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                let can_act = !self.inspecting && self.tools.is_ready();

                let analyze_btn = ui.add_enabled(
                    can_act && !self.url_input.trim().is_empty(),
                    egui::Button::new("Analizar").min_size(Vec2::new(86.0, 32.0)),
                );
                if analyze_btn.clicked() {
                    self.start_inspect(ctx, false);
                }

                let dl_btn = ui.add_enabled(
                    can_act && !self.url_input.trim().is_empty(),
                    egui::Button::new(RichText::new("Descargar").strong().color(Color32::WHITE))
                        .fill(ACCENT)
                        .min_size(Vec2::new(104.0, 32.0)),
                );
                if dl_btn.clicked() || (enter_pressed && can_act && !self.url_input.trim().is_empty())
                {
                    self.start_inspect(ctx, true);
                }
            });

            if let Ok((_, source, has_playlist)) = normalize_and_validate_url(&self.url_input) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let color = match source {
                        SourceKind::YouTubeMusic => ACCENT,
                        SourceKind::YouTube => Color32::from_rgb(220, 38, 38),
                    };
                    pill(ui, source.label(), color);
                    if has_playlist {
                        pill(ui, "PLAYLIST DETECTADA", Color32::from_rgb(124, 58, 237));
                    }
                });
            }

            ui.add_space(10.0);

            // Format + Quality + Concurrency row
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                // Format toggle
                for fmt in [Format::Mp3, Format::Mp4] {
                    let selected = self.settings.format == fmt;
                    let fill = if selected {
                        if fmt == Format::Mp3 {
                            ACCENT
                        } else {
                            ACCENT_MP4
                        }
                    } else {
                        BG_ELEVATED
                    };
                    let btn = egui::Button::new(
                        RichText::new(fmt.label())
                            .color(if selected { Color32::WHITE } else { TEXT_MUTED })
                            .strong(),
                    )
                    .fill(fill)
                    .min_size(Vec2::new(108.0, 28.0));
                    if ui.add(btn).clicked() {
                        self.settings.format = fmt;
                        settings_dirty = true;
                    }
                }

                ui.separator();

                // Quality selector
                ui.label(RichText::new("Calidad:").color(TEXT_MUTED));
                match self.settings.format {
                    Format::Mp3 => {
                        egui::ComboBox::from_id_salt("mp3_quality")
                            .selected_text(self.settings.mp3_quality.label())
                            .show_ui(ui, |ui| {
                                for q in Mp3Quality::ALL {
                                    if ui
                                        .selectable_value(&mut self.settings.mp3_quality, q, q.label())
                                        .changed()
                                    {
                                        settings_dirty = true;
                                    }
                                }
                            });
                    }
                    Format::Mp4 => {
                        egui::ComboBox::from_id_salt("mp4_quality")
                            .selected_text(self.settings.mp4_quality.label())
                            .show_ui(ui, |ui| {
                                for q in Mp4Quality::ALL {
                                    if ui
                                        .selectable_value(&mut self.settings.mp4_quality, q, q.label())
                                        .changed()
                                    {
                                        settings_dirty = true;
                                    }
                                }
                            });
                    }
                }

                ui.separator();

                ui.label(RichText::new("Simultáneas:").color(TEXT_MUTED));
                egui::ComboBox::from_id_salt("max_concurrent")
                    .width(56.0)
                    .selected_text(self.settings.max_concurrent.to_string())
                    .show_ui(ui, |ui| {
                        for n in 1..=5usize {
                            if ui
                                .selectable_value(&mut self.settings.max_concurrent, n, n.to_string())
                                .changed()
                            {
                                self.manager.set_max_concurrent(n);
                                settings_dirty = true;
                            }
                        }
                    });
            });

            ui.add_space(6.0);

            // Checkboxes row
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if ui
                    .checkbox(&mut self.settings.embed_metadata, "Incrustar metadatos")
                    .on_hover_text("Guarda título, artista, álbum y año en el archivo")
                    .changed()
                {
                    settings_dirty = true;
                }
                if self.settings.format == Format::Mp3
                    && ui
                        .checkbox(&mut self.settings.embed_thumbnail, "Incrustar carátula")
                        .on_hover_text("Incrusta la portada (JPG) dentro del archivo MP3")
                        .changed()
                {
                    settings_dirty = true;
                }
                if ui
                    .checkbox(&mut self.settings.include_playlist, "Playlist completa")
                    .on_hover_text("Si el enlace incluye una playlist, descarga todos los elementos")
                    .changed()
                {
                    settings_dirty = true;
                }
                if ui
                    .checkbox(&mut self.settings.playlist_subfolder, "Subcarpeta por playlist")
                    .on_hover_text("Crea una carpeta con el nombre de la playlist")
                    .changed()
                {
                    settings_dirty = true;
                }
            });

            ui.add_space(8.0);

            // Output folder row
            ui.horizontal(|ui| {
                ui.label(RichText::new("Destino:").color(TEXT_MUTED));
                let dir_str = self.settings.output_dir.to_string_lossy().into_owned();
                ui.label(
                    RichText::new(dir_str)
                        .monospace()
                        .size(12.0)
                        .color(TEXT_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Abrir carpeta").clicked() {
                        let _ = std::fs::create_dir_all(&self.settings.output_dir);
                        open_in_explorer(&self.settings.output_dir);
                    }
                    if ui.button("Cambiar...").clicked()
                        && let Some(folder) = rfd::FileDialog::new()
                            .set_directory(&self.settings.output_dir)
                            .pick_folder()
                    {
                        self.settings.output_dir = folder;
                        settings_dirty = true;
                    }
                });
            });

            if self.inspecting {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("Analizando enlace con yt-dlp...")
                            .color(TEXT_MUTED)
                            .italics(),
                    );
                });
            }

            if !self.tools.is_ready() && self.tools_rx.is_none() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Falta yt-dlp o ffmpeg en el PATH. Instálalos y pulsa ↻ para continuar.",
                    )
                    .color(COLOR_ERR),
                );
            } else if let Some((color, msg)) = &self.banner {
                let mut clear_banner = false;
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(msg).color(*color));
                    if ui.small_button("✕").clicked() {
                        clear_banner = true;
                    }
                });
                if clear_banner {
                    self.banner = None;
                }
            }
        });

        if settings_dirty {
            save_settings(&self.settings);
        }
    }

    fn render_inspected_panel(&mut self, ui: &mut egui::Ui) {
        let mut action_enqueue = false;
        let mut action_close = false;

        if let Some(target) = &mut self.inspected {
            card_frame().show(ui, |ui| {
                let selected_count = target
                    .entries
                    .iter()
                    .filter(|e| e.selected && !e.unavailable)
                    .count();

                ui.horizontal(|ui| {
                    pill(ui, target.source.label(), ACCENT);
                    if target.is_playlist {
                        pill(
                            ui,
                            &format!("PLAYLIST · {} pistas", target.entries.len()),
                            Color32::from_rgb(124, 58, 237),
                        );
                    }
                    ui.label(RichText::new(&target.title).strong().size(15.0));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cerrar").clicked() {
                            action_close = true;
                        }
                        if ui
                            .add_enabled(
                                selected_count > 0,
                                egui::Button::new(
                                    RichText::new(format!("Agregar a cola ({selected_count})"))
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(ACCENT),
                            )
                            .clicked()
                        {
                            action_enqueue = true;
                        }
                    });
                });

                if target.is_playlist {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.small_button("Seleccionar todo").clicked() {
                            for e in &mut target.entries {
                                if !e.unavailable {
                                    e.selected = true;
                                }
                            }
                        }
                        if ui.small_button("Ninguno").clicked() {
                            for e in &mut target.entries {
                                e.selected = false;
                            }
                        }
                        if let Some(up) = &target.uploader {
                            ui.label(RichText::new(format!("Autor: {up}")).color(TEXT_MUTED));
                        }
                    });
                }

                ui.add_space(6.0);
                let max_h = if target.is_playlist { 200.0 } else { 42.0 };
                egui::ScrollArea::vertical()
                    .id_salt("inspect_entries_scroll")
                    .max_height(max_h)
                    .show(ui, |ui| {
                        for (idx, entry) in target.entries.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add_enabled(
                                    !entry.unavailable,
                                    egui::Checkbox::without_text(&mut entry.selected),
                                );
                                ui.label(
                                    RichText::new(format!("{:>2}.", idx + 1))
                                        .monospace()
                                        .color(TEXT_MUTED),
                                );
                                let title_color = if entry.unavailable {
                                    TEXT_MUTED
                                } else {
                                    TEXT_PRIMARY
                                };
                                ui.label(RichText::new(&entry.title).color(title_color));
                                if let Some(artist) = &entry.artist {
                                    ui.label(
                                        RichText::new(format!("— {artist}"))
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format_duration(entry.duration_secs))
                                                .monospace()
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            });
                        }
                    });
            });
            ui.add_space(10.0);
        }

        if action_enqueue {
            if let Some(target) = self.inspected.take() {
                self.url_input.clear();
                self.enqueue_inspected(target);
            }
        } else if action_close {
            self.inspected = None;
        }
    }

    fn render_tabs_bar(&mut self, ui: &mut egui::Ui) {
        let active_count = self.tasks.iter().filter(|t| t.status.is_active()).count();
        let total_tasks = self.tasks.len();

        ui.horizontal(|ui| {
            let queue_label = if active_count > 0 {
                format!("Cola de descargas ({active_count} activas / {total_tasks})")
            } else {
                format!("Cola de descargas ({total_tasks})")
            };
            if tab_button(ui, &queue_label, self.active_tab == ActiveTab::Queue) {
                self.active_tab = ActiveTab::Queue;
            }

            let hist_label = format!("Historial ({})", self.history.len());
            if tab_button(ui, &hist_label, self.active_tab == ActiveTab::History) {
                self.active_tab = ActiveTab::History;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match self.active_tab {
                    ActiveTab::Queue => {
                        if ui
                            .add_enabled(active_count > 0, egui::Button::new("Cancelar todo"))
                            .clicked()
                        {
                            self.manager.cancel_all();
                            for t in &mut self.tasks {
                                if t.status.is_active() {
                                    t.status = DownloadStatus::Cancelled;
                                }
                            }
                        }
                        let failed_count = self
                            .tasks
                            .iter()
                            .filter(|t| matches!(t.status, DownloadStatus::Failed(_)))
                            .count();
                        if failed_count > 0
                            && ui
                                .button(format!("Reintentar fallidos ({failed_count})"))
                                .clicked()
                        {
                            let mut to_retry = Vec::new();
                            self.tasks.retain(|t| {
                                if matches!(t.status, DownloadStatus::Failed(_)) {
                                    to_retry.push(t.clone());
                                    false
                                } else {
                                    true
                                }
                            });
                            for mut task in to_retry {
                                task.id = self.alloc_id();
                                task.status = DownloadStatus::Queued;
                                task.created_at = Local::now().format("%H:%M:%S").to_string();
                                self.manager.enqueue(task.clone());
                                self.tasks.insert(0, task);
                            }
                        }
                        let has_terminal = self.tasks.iter().any(|t| t.status.is_terminal());
                        if ui
                            .add_enabled(has_terminal, egui::Button::new("Limpiar finalizados"))
                            .clicked()
                        {
                            self.tasks.retain(|t| t.status.is_active());
                        }
                    }
                    ActiveTab::History => {
                        if ui
                            .add_enabled(
                                !self.history.is_empty(),
                                egui::Button::new("Limpiar historial"),
                            )
                            .clicked()
                        {
                            self.history.clear();
                            save_history(&self.history);
                        }
                    }
                }
            });
        });
    }

    fn render_queue_tab(&mut self, ui: &mut egui::Ui) {
        if self.tasks.is_empty() {
            card_frame().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    ui.label(
                        RichText::new("La cola de descargas está vacía")
                            .size(15.0)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Pega un enlace de YouTube o YouTube Music arriba para exportar en MP3 o MP4.",
                        )
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(28.0);
                });
            });
            return;
        }

        let mut cancel_ids = Vec::new();
        let mut remove_ids = Vec::new();
        let mut retry_tasks = Vec::new();

        egui::ScrollArea::vertical()
            .id_salt("queue_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for task in &self.tasks {
                    card_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let fmt_color = match task.options.format {
                                Format::Mp3 => ACCENT,
                                Format::Mp4 => ACCENT_MP4,
                            };
                            pill(
                                ui,
                                &format!(
                                    "{} · {}",
                                    task.options.format.short_label(),
                                    task.options.quality_short_label()
                                ),
                                fmt_color,
                            );
                            pill(ui, task.source.label(), BG_ELEVATED);
                            if let Some(pl) = &task.playlist_name {
                                pill(ui, pl, Color32::from_rgb(76, 29, 149));
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| match &task.status {
                                    DownloadStatus::Queued
                                    | DownloadStatus::Starting
                                    | DownloadStatus::Downloading { .. }
                                    | DownloadStatus::PostProcessing(_) => {
                                        if ui.small_button("Cancelar").clicked() {
                                            cancel_ids.push(task.id);
                                        }
                                    }
                                    DownloadStatus::Completed { file_path } => {
                                        if ui.small_button("Quitar").clicked() {
                                            remove_ids.push(task.id);
                                        }
                                        if ui.small_button("Abrir carpeta").clicked() {
                                            if let Some(fp) = file_path
                                                && fp.exists()
                                            {
                                                open_in_explorer(fp);
                                            } else {
                                                open_in_explorer(&resolve_output_dir(task));
                                            }
                                        }
                                    }
                                    DownloadStatus::Failed(_) | DownloadStatus::Cancelled => {
                                        if ui.small_button("Quitar").clicked() {
                                            remove_ids.push(task.id);
                                        }
                                        if ui.small_button("Reintentar").clicked() {
                                            retry_tasks.push(task.clone());
                                            remove_ids.push(task.id);
                                        }
                                    }
                                },
                            );
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&task.title).strong().color(TEXT_PRIMARY));
                            if let Some(artist) = &task.artist {
                                ui.label(
                                    RichText::new(format!("· {artist}"))
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                        });

                        ui.add_space(6.0);
                        match &task.status {
                            DownloadStatus::Queued => {
                                ui.label(
                                    RichText::new("En espera en la cola...")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                            DownloadStatus::Starting => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new("Conectando y obteniendo streams...")
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            }
                            DownloadStatus::Downloading {
                                percent,
                                speed,
                                eta,
                            } => {
                                let bar = egui::ProgressBar::new((*percent / 100.0).clamp(0.0, 1.0))
                                    .desired_height(16.0)
                                    .text(format!("{percent:.1}%  ·  {speed}  ·  ETA {eta}"));
                                ui.add(bar);
                            }
                            DownloadStatus::PostProcessing(stage) => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(stage).size(12.0).color(COLOR_WARN),
                                    );
                                });
                            }
                            DownloadStatus::Completed { file_path } => {
                                let suffix = file_path
                                    .as_ref()
                                    .and_then(|p| p.file_name())
                                    .map(|n| format!(" — {}", n.to_string_lossy()))
                                    .unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("✓ Completado{suffix}"))
                                        .size(12.0)
                                        .color(COLOR_OK),
                                );
                            }
                            DownloadStatus::Failed(err) => {
                                ui.label(
                                    RichText::new(format!("✕ Error: {err}"))
                                        .size(12.0)
                                        .color(COLOR_ERR),
                                );
                            }
                            DownloadStatus::Cancelled => {
                                ui.label(
                                    RichText::new("Cancelado")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
            });

        for id in cancel_ids {
            self.manager.cancel(id);
            if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                t.status = DownloadStatus::Cancelled;
            }
        }
        if !remove_ids.is_empty() {
            self.tasks.retain(|t| !remove_ids.contains(&t.id));
        }
        for mut task in retry_tasks {
            task.id = self.alloc_id();
            task.status = DownloadStatus::Queued;
            task.created_at = Local::now().format("%H:%M:%S").to_string();
            self.manager.enqueue(task.clone());
            self.tasks.insert(0, task);
        }
    }

    fn render_history_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.history_search)
                    .hint_text("Buscar en historial...")
                    .desired_width(240.0),
            );
            for (flt, label) in [
                (HistoryFilter::All, "Todos"),
                (HistoryFilter::Mp3, "MP3"),
                (HistoryFilter::Mp4, "MP4"),
            ] {
                if ui
                    .selectable_label(self.history_filter == flt, label)
                    .clicked()
                {
                    self.history_filter = flt;
                }
            }
        });
        ui.add_space(8.0);

        let query = self.history_search.trim().to_ascii_lowercase();
        let filtered: Vec<HistoryEntry> = self
            .history
            .iter()
            .filter(|h| match self.history_filter {
                HistoryFilter::All => true,
                HistoryFilter::Mp3 => h.format == Format::Mp3,
                HistoryFilter::Mp4 => h.format == Format::Mp4,
            })
            .filter(|h| {
                query.is_empty()
                    || h.title.to_ascii_lowercase().contains(&query)
                    || h.url.to_ascii_lowercase().contains(&query)
                    || h.artist
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect();

        if filtered.is_empty() {
            card_frame().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(RichText::new("Sin registros en el historial.").color(TEXT_MUTED));
                    ui.add_space(24.0);
                });
            });
            return;
        }

        let mut redownload: Option<HistoryEntry> = None;

        egui::ScrollArea::vertical()
            .id_salt("history_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in &filtered {
                    card_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let status_color = if entry.success { COLOR_OK } else { COLOR_ERR };
                            pill(ui, if entry.success { "OK" } else { "ERROR" }, status_color);
                            let fmt_color = match entry.format {
                                Format::Mp3 => ACCENT,
                                Format::Mp4 => ACCENT_MP4,
                            };
                            pill(
                                ui,
                                &format!("{} · {}", entry.format.short_label(), entry.quality_label),
                                fmt_color,
                            );
                            pill(ui, entry.source.label(), BG_ELEVATED);
                            ui.label(
                                RichText::new(&entry.completed_at)
                                    .size(11.0)
                                    .monospace()
                                    .color(TEXT_MUTED),
                            );

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Re-descargar").clicked() {
                                        redownload = Some(entry.clone());
                                    }
                                    if entry.success && ui.small_button("Abrir").clicked() {
                                        if let Some(fp) = &entry.file_path
                                            && fp.exists()
                                        {
                                            open_in_explorer(fp);
                                        } else if entry.output_dir.exists() {
                                            open_in_explorer(&entry.output_dir);
                                        }
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&entry.title).strong().color(TEXT_PRIMARY));
                            if let Some(artist) = &entry.artist {
                                ui.label(
                                    RichText::new(format!("· {artist}"))
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                        });
                        if let Some(err) = &entry.error {
                            ui.label(RichText::new(err).size(11.5).color(COLOR_ERR));
                        }
                    });
                    ui.add_space(6.0);
                }
            });

        if let Some(entry) = redownload {
            self.enqueue_single(entry.url, entry.title, entry.artist, entry.source, None);
            self.active_tab = ActiveTab::Queue;
            self.banner = Some((COLOR_OK, "Agregado nuevamente a la cola.".to_string()));
        }
    }
}

impl eframe::App for ExporterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.ctx_registered {
            self.manager.set_repaint_ctx(ctx.clone());
            self.ctx_registered = true;
        }

        self.poll_background();

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_CANVAS).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                self.render_header(ui, ctx);
                ui.add_space(12.0);
                self.render_composer(ui, ctx);
                ui.add_space(10.0);
                self.render_inspected_panel(ui);
                self.render_tabs_bar(ui);
                ui.add_space(8.0);
                match self.active_tab {
                    ActiveTab::Queue => self.render_queue_tab(ui),
                    ActiveTab::History => self.render_history_tab(ui),
                }
            });
    }
}

fn spawn_tool_check(ctx: egui::Context) -> mpsc::Receiver<ToolStatus> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let status = check_tools();
        let _ = tx.send(status);
        ctx.request_repaint();
    });
    rx
}

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_CARD;
    visuals.extreme_bg_color = Color32::from_rgb(16, 18, 24);
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 42, 56);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.selection.bg_fill = ACCENT;
    ctx.set_visuals(visuals);
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

fn pill(ui: &mut egui::Ui, text: &str, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(Color32::WHITE));
        });
}

fn status_pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, color))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color));
        });
}

fn tab_button(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let btn = egui::Button::new(
        RichText::new(label)
            .strong()
            .color(if active { Color32::WHITE } else { TEXT_MUTED }),
    )
    .fill(if active { BG_ELEVATED } else { Color32::TRANSPARENT })
    .stroke(Stroke::new(
        1.0_f32,
        if active { ACCENT } else { BORDER_SUBTLE },
    ))
    .min_size(Vec2::new(140.0, 30.0));
    ui.add(btn).clicked()
}
