#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;

use core::{
    APP_NAME, APP_VERSION, DepStatus, InstallConfig, InstallProgress, UninstallConfig,
    UninstallProgress, detect_dependencies, detect_existing_install_dir, is_uninstall_mode,
    launch_installed_app, run_install, run_uninstall, schedule_self_delete, user_data_dir,
    validate_install_dir,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

const BG_CANVAS: Color32 = Color32::from_rgb(13, 14, 18);
const BG_CARD: Color32 = Color32::from_rgb(21, 23, 30);
const BG_ELEVATED: Color32 = Color32::from_rgb(28, 31, 41);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(40, 44, 58);
const ACCENT: Color32 = Color32::from_rgb(225, 29, 72);
const COLOR_OK: Color32 = Color32::from_rgb(16, 185, 129);
const COLOR_WARN: Color32 = Color32::from_rgb(245, 158, 11);
const COLOR_ERR: Color32 = Color32::from_rgb(239, 68, 68);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(243, 244, 246);
const TEXT_MUTED: Color32 = Color32::from_rgb(156, 163, 175);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WizardStep {
    Welcome,
    Destination,
    Dependencies,
    Installing,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UninstallStep {
    Confirm,
    Running,
    Done,
}

enum AppMode {
    Install(InstallWizard),
    Uninstall(UninstallWizard),
}

struct InstallWizard {
    step: WizardStep,
    cfg: InstallConfig,
    deps: DepStatus,
    deps_checked: bool,
    deps_rx: Option<mpsc::Receiver<DepStatus>>,
    progress_rx: Option<mpsc::Receiver<InstallProgress>>,
    progress_fraction: f32,
    progress_label: String,
    logs: Vec<String>,
    result: Option<Result<PathBuf, String>>,
    launch_after: bool,
    error_banner: Option<String>,
}

struct UninstallWizard {
    step: UninstallStep,
    cfg: UninstallConfig,
    progress_rx: Option<mpsc::Receiver<UninstallProgress>>,
    progress_fraction: f32,
    progress_label: String,
    logs: Vec<String>,
    result: Option<Result<Option<PathBuf>, String>>,
    self_delete_scheduled: bool,
}

struct SetupApp {
    mode: AppMode,
}

impl SetupApp {
    fn new(cc: &eframe::CreationContext<'_>, uninstall: bool) -> Self {
        apply_theme(&cc.egui_ctx);
        let mode = if uninstall {
            AppMode::Uninstall(UninstallWizard {
                step: UninstallStep::Confirm,
                cfg: UninstallConfig {
                    install_dir: detect_existing_install_dir(),
                    remove_user_data: false,
                },
                progress_rx: None,
                progress_fraction: 0.0,
                progress_label: String::new(),
                logs: Vec::new(),
                result: None,
                self_delete_scheduled: false,
            })
        } else {
            let deps_rx = spawn_dep_check(cc.egui_ctx.clone());
            AppMode::Install(InstallWizard {
                step: WizardStep::Welcome,
                cfg: InstallConfig::default_config(),
                deps: DepStatus::default(),
                deps_checked: false,
                deps_rx: Some(deps_rx),
                progress_rx: None,
                progress_fraction: 0.0,
                progress_label: "Preparando...".to_string(),
                logs: Vec::new(),
                result: None,
                launch_after: true,
                error_banner: None,
            })
        };
        Self { mode }
    }
}

impl eframe::App for SetupApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        match &mut self.mode {
            AppMode::Install(w) => render_install_wizard(w, ctx),
            AppMode::Uninstall(w) => render_uninstall_wizard(w, ctx),
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let AppMode::Uninstall(w) = &mut self.mode
            && !w.self_delete_scheduled
            && let Some(Ok(Some(uninst_exe))) = &w.result
        {
            w.self_delete_scheduled = true;
            schedule_self_delete(uninst_exe, &w.cfg.install_dir);
        }
    }
}

fn spawn_dep_check(ctx: egui::Context) -> mpsc::Receiver<DepStatus> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let status = detect_dependencies();
        let _ = tx.send(status);
        ctx.request_repaint();
    });
    rx
}

fn render_install_wizard(w: &mut InstallWizard, ctx: &egui::Context) {
    // Poll dependency check
    if let Some(rx) = &w.deps_rx
        && let Ok(status) = rx.try_recv()
    {
        w.cfg.install_ytdlp = status.ytdlp.is_none();
        w.cfg.install_ffmpeg = status.ffmpeg.is_none();
        w.deps = status;
        w.deps_checked = true;
        w.deps_rx = None;
    }

    // Poll installation progress
    if let Some(rx) = &w.progress_rx {
        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                InstallProgress::Step { fraction, label } => {
                    w.progress_fraction = fraction;
                    w.progress_label = label;
                }
                InstallProgress::Log(line) => w.logs.push(line),
                InstallProgress::Finished(res) => {
                    w.result = Some(res);
                    w.step = WizardStep::Done;
                    finished = true;
                }
            }
        }
        if finished {
            w.progress_rx = None;
        }
    }

    egui::TopBottomPanel::top("setup_header")
        .frame(egui::Frame::new().fill(BG_CARD).inner_margin(Margin::symmetric(20, 14)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                pill(ui, "SETUP", ACCENT);
                ui.label(
                    RichText::new(format!("{APP_NAME} v{APP_VERSION}"))
                        .size(18.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let step_idx = match w.step {
                        WizardStep::Welcome => "Paso 1 de 4 · Bienvenida",
                        WizardStep::Destination => "Paso 2 de 4 · Destino",
                        WizardStep::Dependencies => "Paso 3 de 4 · Dependencias",
                        WizardStep::Installing => "Paso 4 de 4 · Instalando",
                        WizardStep::Done => "Instalación finalizada",
                    };
                    ui.label(RichText::new(step_idx).size(12.0).color(TEXT_MUTED));
                });
            });
        });

    egui::TopBottomPanel::bottom("setup_footer")
        .frame(
            egui::Frame::new()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .inner_margin(Margin::symmetric(20, 12)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let can_cancel = !matches!(w.step, WizardStep::Installing | WizardStep::Done);
                if can_cancel && ui.button("Cancelar").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match w.step {
                        WizardStep::Welcome => {
                            if accent_button(ui, "Siguiente →").clicked() {
                                w.step = WizardStep::Destination;
                            }
                        }
                        WizardStep::Destination => {
                            if accent_button(ui, "Siguiente →").clicked() {
                                match validate_install_dir(&w.cfg.install_dir) {
                                    Ok(()) => {
                                        w.error_banner = None;
                                        w.step = WizardStep::Dependencies;
                                    }
                                    Err(e) => w.error_banner = Some(e),
                                }
                            }
                            if ui.button("← Atrás").clicked() {
                                w.step = WizardStep::Welcome;
                            }
                        }
                        WizardStep::Dependencies => {
                            if accent_button(ui, "Instalar").clicked() {
                                start_installation(w, ctx);
                            }
                            if ui.button("← Atrás").clicked() {
                                w.step = WizardStep::Destination;
                            }
                        }
                        WizardStep::Installing => {
                            ui.add_enabled(false, egui::Button::new("Instalando..."));
                        }
                        WizardStep::Done => {
                            if accent_button(ui, "Finalizar").clicked() {
                                if w.launch_after
                                    && let Some(Ok(exe)) = &w.result
                                {
                                    launch_installed_app(exe);
                                }
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                    }
                });
            });
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG_CANVAS).inner_margin(Margin::same(22)))
        .show(ctx, |ui| match w.step {
            WizardStep::Welcome => {
                ui.label(
                    RichText::new(format!("Bienvenido al instalador de {APP_NAME}"))
                        .size(20.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Este asistente instalará YT Exporter en tu equipo para exportar audio MP3 (con metadatos y carátula) y video MP4 desde YouTube y YouTube Music.",
                    )
                    .color(TEXT_MUTED),
                );
                ui.add_space(16.0);
                card_frame().show(ui, |ui| {
                    ui.label(RichText::new("Qué incluye esta instalación:").strong());
                    ui.add_space(6.0);
                    for item in [
                        "• Aplicación nativa en Rust (sin ventana de consola, instalación por usuario sin permisos de administrador)",
                        "• Accesos directos opcionales en Escritorio y Menú Inicio",
                        "• Verificación e instalación automática de yt-dlp y ffmpeg si faltan",
                        "• Registro en Aplicaciones instaladas de Windows y desinstalador limpio",
                    ] {
                        ui.label(RichText::new(item).size(13.0).color(TEXT_PRIMARY));
                        ui.add_space(3.0);
                    }
                });
            }
            WizardStep::Destination => {
                ui.label(
                    RichText::new("Carpeta de instalación y accesos directos")
                        .size(18.0)
                        .strong(),
                );
                ui.add_space(10.0);

                card_frame().show(ui, |ui| {
                    ui.label(RichText::new("Carpeta destino:").color(TEXT_MUTED));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let mut dir_str = w.cfg.install_dir.to_string_lossy().into_owned();
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut dir_str)
                                .desired_width((ui.available_width() - 105.0).max(200.0)),
                        );
                        if resp.changed() {
                            w.cfg.install_dir = PathBuf::from(dir_str);
                        }
                        if ui.button("Cambiar...").clicked()
                            && let Some(folder) = rfd::FileDialog::new()
                                .set_directory(
                                    w.cfg.install_dir.parent().unwrap_or(&w.cfg.install_dir),
                                )
                                .pick_folder()
                        {
                            w.cfg.install_dir = folder;
                        }
                    });
                    if let Some(err) = &w.error_banner {
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).color(COLOR_ERR));
                    }
                });

                ui.add_space(12.0);
                card_frame().show(ui, |ui| {
                    ui.label(RichText::new("Integración con Windows:").strong());
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut w.cfg.desktop_shortcut,
                        "Crear acceso directo en el Escritorio",
                    );
                    ui.checkbox(
                        &mut w.cfg.start_menu_shortcut,
                        "Crear acceso directo en el Menú Inicio",
                    );
                    ui.checkbox(
                        &mut w.cfg.register_apps_features,
                        "Registrar en \"Agregar o quitar programas\" con desinstalador",
                    );
                });
            }
            WizardStep::Dependencies => {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Verificación de dependencias")
                            .size(18.0)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("↻ Re-comprobar").clicked() {
                            w.deps_checked = false;
                            w.deps_rx = Some(spawn_dep_check(ctx.clone()));
                        }
                    });
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "YT Exporter utiliza yt-dlp y ffmpeg para descargar, convertir a MP3/MP4 e incrustar carátulas.",
                    )
                    .color(TEXT_MUTED),
                );
                ui.add_space(12.0);

                if !w.deps_checked {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Comprobando herramientas instaladas...");
                    });
                } else {
                    card_frame().show(ui, |ui| {
                        dep_row(
                            ui,
                            "yt-dlp",
                            w.deps.ytdlp.as_deref(),
                            "Motor de descarga de YouTube y YouTube Music",
                            Some((&mut w.cfg.install_ytdlp, "Instalar / actualizar yt-dlp")),
                        );
                        ui.separator();
                        dep_row(
                            ui,
                            "ffmpeg",
                            w.deps.ffmpeg.as_deref(),
                            "Conversión a MP3, remux MP4 y carátulas",
                            Some((&mut w.cfg.install_ffmpeg, "Instalar ffmpeg (vía winget)")),
                        );
                        ui.separator();
                        dep_row(
                            ui,
                            "Node.js (opcional)",
                            w.deps.node.as_deref(),
                            "Ayuda a yt-dlp a resolver desafíos JS de YouTube",
                            None,
                        );
                    });

                    if !w.deps.winget && (w.cfg.install_ytdlp || w.cfg.install_ffmpeg) {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Nota: winget no fue detectado. yt-dlp se descargará directamente desde GitHub; ffmpeg deberá instalarse manualmente.",
                            )
                            .size(12.0)
                            .color(COLOR_WARN),
                        );
                    }
                }
            }
            WizardStep::Installing => {
                ui.label(RichText::new("Instalando YT Exporter...").size(18.0).strong());
                ui.add_space(10.0);
                ui.label(RichText::new(&w.progress_label).color(TEXT_MUTED));
                ui.add_space(6.0);
                ui.add(
                    egui::ProgressBar::new(w.progress_fraction.clamp(0.0, 1.0))
                        .desired_height(18.0)
                        .show_percentage(),
                );
                ui.add_space(12.0);
                render_log_box(ui, &w.logs);
            }
            WizardStep::Done => match &w.result {
                Some(Ok(exe)) => {
                    ui.label(
                        RichText::new("¡Instalación completada!")
                            .size(20.0)
                            .strong()
                            .color(COLOR_OK),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Instalado en: {}", exe.display()))
                            .monospace()
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);
                    ui.checkbox(&mut w.launch_after, "Ejecutar YT Exporter al finalizar");
                    ui.add_space(10.0);
                    render_log_box(ui, &w.logs);
                }
                Some(Err(err)) => {
                    ui.label(
                        RichText::new("Error durante la instalación")
                            .size(20.0)
                            .strong()
                            .color(COLOR_ERR),
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new(err).color(COLOR_ERR));
                    ui.add_space(10.0);
                    render_log_box(ui, &w.logs);
                }
                None => {}
            },
        });
}

fn start_installation(w: &mut InstallWizard, ctx: &egui::Context) {
    let (tx, rx) = mpsc::channel();
    let cfg = w.cfg.clone();
    let winget = w.deps.winget;
    let repaint_ctx = ctx.clone();

    w.step = WizardStep::Installing;
    w.progress_fraction = 0.05;
    w.progress_label = "Iniciando instalación...".to_string();
    w.logs.clear();
    w.progress_rx = Some(rx);

    thread::spawn(move || {
        run_install(cfg, winget, tx, move || {
            repaint_ctx.request_repaint();
        });
    });
}

fn render_uninstall_wizard(w: &mut UninstallWizard, ctx: &egui::Context) {
    if let Some(rx) = &w.progress_rx {
        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                UninstallProgress::Step { fraction, label } => {
                    w.progress_fraction = fraction;
                    w.progress_label = label;
                }
                UninstallProgress::Log(line) => w.logs.push(line),
                UninstallProgress::Finished(res) => {
                    w.result = Some(res);
                    w.step = UninstallStep::Done;
                    finished = true;
                }
            }
        }
        if finished {
            w.progress_rx = None;
        }
    }

    egui::TopBottomPanel::top("uninst_header")
        .frame(egui::Frame::new().fill(BG_CARD).inner_margin(Margin::symmetric(20, 14)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                pill(ui, "DESINSTALAR", COLOR_ERR);
                ui.label(
                    RichText::new(format!("Desinstalador de {APP_NAME}"))
                        .size(18.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
            });
        });

    egui::TopBottomPanel::bottom("uninst_footer")
        .frame(
            egui::Frame::new()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .inner_margin(Margin::symmetric(20, 12)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if w.step == UninstallStep::Confirm && ui.button("Cancelar").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match w.step {
                        UninstallStep::Confirm => {
                            if accent_button(ui, "Desinstalar").clicked() {
                                let (tx, rx) = mpsc::channel();
                                let cfg = w.cfg.clone();
                                let repaint_ctx = ctx.clone();
                                w.step = UninstallStep::Running;
                                w.progress_rx = Some(rx);
                                thread::spawn(move || {
                                    run_uninstall(cfg, tx, move || {
                                        repaint_ctx.request_repaint();
                                    });
                                });
                            }
                        }
                        UninstallStep::Running => {
                            ui.add_enabled(false, egui::Button::new("Desinstalando..."));
                        }
                        UninstallStep::Done => {
                            if accent_button(ui, "Cerrar").clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                    }
                });
            });
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG_CANVAS).inner_margin(Margin::same(22)))
        .show(ctx, |ui| match w.step {
            UninstallStep::Confirm => {
                ui.label(
                    RichText::new(format!("¿Seguro que quieres desinstalar {APP_NAME}?"))
                        .size(18.0)
                        .strong(),
                );
                ui.add_space(10.0);
                card_frame().show(ui, |ui| {
                    ui.label(RichText::new("Ubicación instalada:").color(TEXT_MUTED));
                    ui.label(
                        RichText::new(w.cfg.install_dir.to_string_lossy().into_owned())
                            .monospace()
                            .size(12.0),
                    );
                    ui.add_space(10.0);
                    ui.checkbox(
                        &mut w.cfg.remove_user_data,
                        format!(
                            "Eliminar también historial y configuración ({})",
                            user_data_dir().display()
                        ),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Tus archivos MP3/MP4 ya descargados no se tocarán.",
                        )
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });
            }
            UninstallStep::Running => {
                ui.label(RichText::new(&w.progress_label).color(TEXT_MUTED));
                ui.add_space(6.0);
                ui.add(
                    egui::ProgressBar::new(w.progress_fraction.clamp(0.0, 1.0))
                        .desired_height(18.0)
                        .show_percentage(),
                );
                ui.add_space(12.0);
                render_log_box(ui, &w.logs);
            }
            UninstallStep::Done => {
                ui.label(
                    RichText::new("YT Exporter fue desinstalado correctamente.")
                        .size(18.0)
                        .strong()
                        .color(COLOR_OK),
                );
                ui.add_space(10.0);
                render_log_box(ui, &w.logs);
            }
        });
}

fn dep_row(
    ui: &mut egui::Ui,
    name: &str,
    version: Option<&str>,
    desc: &str,
    install_opt: Option<(&mut bool, &str)>,
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).strong().size(14.0));
                match version {
                    Some(v) => pill(ui, &format!("✓ {v}"), COLOR_OK),
                    None => pill(ui, "No encontrado", COLOR_WARN),
                }
            });
            ui.label(RichText::new(desc).size(12.0).color(TEXT_MUTED));
        });
        if let Some((flag, label)) = install_opt {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(flag, label);
            });
        }
    });
}

fn render_log_box(ui: &mut egui::Ui, logs: &[String]) {
    card_frame().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .max_height(180.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if logs.is_empty() {
                    ui.label(RichText::new("Esperando salida...").color(TEXT_MUTED));
                } else {
                    for line in logs {
                        ui.label(RichText::new(line).monospace().size(11.5).color(TEXT_MUTED));
                    }
                }
            });
    });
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

fn accent_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(ACCENT)
            .min_size(Vec2::new(112.0, 32.0)),
    )
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let exe_path = std::env::current_exe().ok();
    let uninstall = is_uninstall_mode(&args, exe_path.as_deref());

    let title = if uninstall {
        format!("Desinstalar {APP_NAME}")
    } else {
        format!("Instalar {APP_NAME} v{APP_VERSION}")
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([640.0, 460.0])
            .with_min_inner_size([560.0, 400.0]),
        ..Default::default()
    };

    eframe::run_native(
        "YT Exporter Setup",
        options,
        Box::new(move |cc| Ok(Box::new(SetupApp::new(cc, uninstall)))),
    )
}
